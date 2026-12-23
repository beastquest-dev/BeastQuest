using System.Diagnostics.Tracing;
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Text;
using SkuaRunner.Protocol;

namespace SkuaRunner.Runtime;

/// <summary>
/// Keeps the runner's only peer BeastQuest's control connection. This is the second layer: the macOS
/// sandbox (no network at all) is the boundary, because code in this process can reach around anything
/// in-process with reflection or P/Invoke.
/// <list type="bullet">
/// <item>HttpClient, WebClient and WebRequest get a default proxy that goes nowhere (127.0.0.1 port 0, which
/// no one can listen on), so a script's web request fails with an ordinary HttpRequestException and nothing
/// is looked up: with a proxy, HttpClient does not resolve the target name. (Throwing from the proxy does
/// not work: HttpClient swallows proxy errors and connects directly.)</item>
/// <item>Each web request is reported once per destination, from the runtime's own HTTP telemetry
/// (RequestStart: scheme, host, port).</item>
/// <item>Every socket connect and DNS lookup in the process is watched through the runtime's telemetry
/// events, which fire on the calling thread before the connect starts. Anything other than the control socket
/// path (developer mode) or the dead proxy ends the process at once (exit code 7) after writing the reason to
/// stderr and closing the control connection.</item>
/// </list>
/// What this does not stop: UDP datagrams sent without Connect (SendTo), and native code called through
/// P/Invoke. The sandbox stops both; <c>--inspect</c> lists such API use for review.
/// </summary>
internal sealed class NetworkGuard : EventListener
{
    public const int ExitCode = 7;

    /// <summary>Where web requests are sent: nothing listens on port 0, and the sandbox denies the connect anyway.</summary>
    internal static readonly IPEndPoint DeadProxy = new(IPAddress.Loopback, 0);

    private static HostEndpoint? _allowed;
    private static Action<string>? _onViolation;
    private static Action<string>? _onBlockedRequest;
    private static readonly HashSet<string> LoggedDestinations = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>
    /// Installs the guard for the life of the process. Call before anything opens a socket.
    /// <paramref name="onBlockedRequest"/> gets one line per destination a web request went to (the first
    /// request to each host; a script that retries in a loop does not flood the log).
    /// </summary>
    public static NetworkGuard Install(HostEndpoint allowed, Action<string> onViolation, Action<string> onBlockedRequest)
    {
        _allowed = allowed;
        _onViolation = onViolation;
        _onBlockedRequest = onBlockedRequest;
        WebProxy proxy = new(new Uri($"http://{DeadProxy}/"), BypassOnLocal: false);
        System.Net.Http.HttpClient.DefaultProxy = proxy;
#pragma warning disable SYSLIB0014 // WebRequest is obsolete, but scripts may still use it; its default proxy must be the dead one too.
        WebRequest.DefaultWebProxy = proxy;
#pragma warning restore SYSLIB0014
        return new NetworkGuard();
    }

    /// <summary>Reports a web request the first time its destination (scheme, host, port) is seen.</summary>
    private static void ReportWebRequest(string scheme, string host, int port)
    {
        string destination = $"{scheme}://{host}:{port}";
        bool first;
        lock (LoggedDestinations)
            first = LoggedDestinations.Add(destination);
        if (!first)
            return;
        bool defaultPort = (scheme == "http" && port == 80) || (scheme == "https" && port == 443);
        string url = $"{scheme}://{host}{(defaultPort ? "" : $":{port}")}";
        _onBlockedRequest?.Invoke($"blocked a web request from the script: {url} (scripts may only talk to BeastQuest)");
    }

    protected override void OnEventSourceCreated(EventSource source)
    {
        if (source.Name is "System.Net.Sockets" or "System.Net.NameResolution" or "System.Net.Http")
            EnableEvents(source, EventLevel.Informational);
    }

    protected override void OnEventWritten(EventWrittenEventArgs e)
    {
        if (_allowed is null || e.Payload is null || e.Payload.Count == 0)
            return;
        if (e.EventSource.Name == "System.Net.Http")
        {
            if (e.EventName == "RequestStart" && e.Payload.Count >= 3)
                ReportWebRequest(e.Payload[0]?.ToString() ?? "?", e.Payload[1]?.ToString() ?? "?",
                    e.Payload[2] is int port ? port : -1);
            return;
        }
        string? target = e.Payload[0]?.ToString();
        if (target is null)
            return;
        if (e.EventSource.Name == "System.Net.Sockets" && e.EventName == "ConnectStart")
        {
            if (target.StartsWith("Unix:", StringComparison.Ordinal))
            {
                string? path = ParseUnixPath(target);
                if (_allowed is not HostEndpoint.SocketPath sp || path is null || !SamePath(path, sp.Path))
                    Violation($"blocked a connection to the Unix socket {path ?? target}; only BeastQuest's control connection is allowed");
                return;
            }
            IPEndPoint? endpoint = ParseSocketAddress(target);
            if (endpoint is null || !endpoint.Equals(DeadProxy))
                Violation($"blocked a connection to {endpoint?.ToString() ?? target}; only BeastQuest's control connection is allowed");
        }
        else if (e.EventSource.Name == "System.Net.NameResolution" && e.EventName == "ResolutionStart")
        {
            if (!IPAddress.TryParse(target, out IPAddress? ip) || !IPAddress.IsLoopback(ip))
                Violation($"blocked a DNS lookup of \"{target}\"; the runner talks to BeastQuest only");
        }
    }

    private static void Violation(string message)
    {
        string text = $"skua-runner: network guard: {message}";
        Terminal.Error(text);
        try
        {
            _onViolation?.Invoke(text);
        }
        catch (Exception e)
        {
            Terminal.Error($"skua-runner: network guard: could not tell BeastQuest: {e.Message}");
        }
        // No exit handlers: a script could register one that never returns.
        Terminate.Now(ExitCode);
    }

    private static bool SamePath(string a, string b)
        => string.Equals(a, b, StringComparison.Ordinal) || string.Equals(Sandbox.RealPath(a), Sandbox.RealPath(b), StringComparison.Ordinal);

    /// <summary>
    /// The path in a Unix-domain SocketAddress text ("Unix:Size:{b2,b3,...}"): the bytes after the family are
    /// the NUL-terminated path (sun_path).
    /// </summary>
    internal static string? ParseUnixPath(string text)
    {
        int open = text.IndexOf('{');
        int close = text.LastIndexOf('}');
        if (open < 0 || close <= open)
            return null;
        try
        {
            byte[] bytes = text[(open + 1)..close].Split(',', StringSplitOptions.RemoveEmptyEntries)
                .Select(b => byte.Parse(b.Trim(), CultureInfo.InvariantCulture)).ToArray();
            int end = Array.IndexOf(bytes, (byte)0);
            string path = Encoding.UTF8.GetString(bytes, 0, end < 0 ? bytes.Length : end);
            return path.Length == 0 ? null : path;
        }
        catch (Exception e) when (e is FormatException or OverflowException)
        {
            return null;
        }
    }

    /// <summary>
    /// Reads the SocketAddress text the Sockets telemetry writes, "Family:Size:{b2,b3,...}": the bytes
    /// listed start after the two family bytes, so the port is the first two (big-endian), then the IPv4
    /// address (4 bytes), or for IPv6 the 4-byte flow info and then the 16-byte address.
    /// Example: "InterNetwork:16:{203,63,127,0,0,1,0,0,0,0,0,0,0,0}" is 127.0.0.1:52031.
    /// </summary>
    internal static IPEndPoint? ParseSocketAddress(string text)
    {
        int open = text.IndexOf('{');
        int close = text.LastIndexOf('}');
        int colon = text.IndexOf(':');
        if (open < 0 || close <= open || colon <= 0)
            return null;
        string family = text[..colon];
        byte[] bytes;
        try
        {
            bytes = text[(open + 1)..close].Split(',').Select(b => byte.Parse(b.Trim(), CultureInfo.InvariantCulture)).ToArray();
        }
        catch (Exception e) when (e is FormatException or OverflowException)
        {
            return null;
        }
        if (bytes.Length < 6)
            return null;
        int port = (bytes[0] << 8) | bytes[1];
        if (family == "InterNetwork")
            return new IPEndPoint(new IPAddress(bytes[2..6]), port);
        if (family == "InterNetworkV6" && bytes.Length >= 22)
        {
            IPAddress v6 = new(bytes[6..22]);
            return new IPEndPoint(v6.IsIPv4MappedToIPv6 ? v6.MapToIPv4() : v6, port);
        }
        return null;
    }
}

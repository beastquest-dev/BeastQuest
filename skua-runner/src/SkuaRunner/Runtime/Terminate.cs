using System.Runtime.InteropServices;

namespace SkuaRunner.Runtime;

/// <summary>
/// Ending the process when it must end. Environment.Exit runs ProcessExit and unload handlers, and a script
/// can register one that never returns; libc _exit runs nothing and cannot be held open.
/// </summary>
internal static class Terminate
{
    private static int _exiting;

    /// <summary>Flushes stdout and stderr (at most 200 ms, a parent that stopped reading must not hold us), then _exit.</summary>
    public static void Now(int code)
    {
        if (Interlocked.Exchange(ref _exiting, 1) == 1)
        {
            // Another thread is already on its way out; never return to the caller.
            Thread.Sleep(Timeout.Infinite);
        }
        Thread flush = new(() =>
        {
            try
            {
                Console.Out.Flush();
                Console.Error.Flush();
            }
            catch (Exception e) when (e is IOException or ObjectDisposedException)
            {
                // Nothing reads us any more.
            }
        })
        { IsBackground = true, Name = "exit-flush" };
        flush.Start();
        flush.Join(200);
        _exit(code);
    }

    /// <summary>
    /// Ends the process with <paramref name="code"/> at <paramref name="deadline"/> (a Stopwatch timestamp)
    /// unless it ended before. The orderly shutdown races this; whichever comes first wins.
    /// </summary>
    public static void ArmWatchdog(long deadline, int code)
    {
        Thread watchdog = new(() =>
        {
            long wait = (deadline - System.Diagnostics.Stopwatch.GetTimestamp()) * 1000 / System.Diagnostics.Stopwatch.Frequency;
            if (wait > 0)
                Thread.Sleep((int)Math.Min(wait, int.MaxValue));
            _exit(code);
        })
        { IsBackground = true, Name = "exit-watchdog" };
        watchdog.Start();
    }

    /// <summary>
    /// The orderly exit for a finished run: Environment.Exit (ProcessExit handlers, file flushes), with a
    /// watchdog that ends the process anyway one second later if a handler holds it open.
    /// </summary>
    public static void Orderly(int code)
    {
        ArmWatchdog(System.Diagnostics.Stopwatch.GetTimestamp() + System.Diagnostics.Stopwatch.Frequency, code);
        Console.Out.Flush();
        Console.Error.Flush();
        Environment.Exit(code);
    }

    [DllImport("libc", EntryPoint = "_exit")]
    private static extern void _exit(int status);
}

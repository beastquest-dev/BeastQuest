using SkuaRunner.Cli;
using SkuaRunner.Compile;

namespace SkuaRunner;

internal static class Program
{
    private static int Main(string[] args)
    {
        CommandLine cl;
        try
        {
            cl = CommandLine.Parse(args);
        }
        catch (UsageException e)
        {
            Terminal.Error($"skua-runner: {e.Message}");
            Console.Error.WriteLine(CommandLine.Usage);
            return ExitCodes.BadArguments;
        }

        int code = cl.Mode switch
        {
            Mode.Help => PrintHelp(),
            Mode.Run => RunCommand.Execute(cl),
            Mode.Options => OptionsCommand.Execute(cl),
            Mode.Check => CheckCommand.Execute(cl),
            Mode.Inspect => Inspector.Execute(cl),
            Mode.Sweep => Sweep.Execute(cl),
            Mode.Index => IndexCommand.Execute(cl),
            Mode.Coverage => CoverageCommand.Execute(cl),
            Mode.Compile => CompileStep.Execute(cl),
            Mode.Version => PrintVersion(),
            _ => throw new InvalidOperationException($"unhandled mode {cl.Mode}"),
        };
        // Exit explicitly: a script may start foreground threads of its own, and those must not keep the
        // process alive after the run is over. A forced exit or a guard stop skips every exit handler (a
        // script can register one that never returns); other exits run them, under a one-second watchdog.
        if (code is ExitCodes.ForcedExit or ExitCodes.NetworkGuard)
            Runtime.Terminate.Now(code);
        Runtime.Terminate.Orderly(code);
        return code;
    }

    private static int PrintVersion()
    {
        Terminal.Print($"skua-runner {CommandLine.BuildVersion}");
        return ExitCodes.Finished;
    }

    private static int PrintHelp()
    {
        Console.WriteLine(CommandLine.Usage);
        return ExitCodes.Finished;
    }
}

/// <summary>--check: resolve includes and compile; print errors with file and line.</summary>
internal static class CheckCommand
{
    public static int Execute(CommandLine cl)
    {
        ResolvedScript resolved;
        try
        {
            resolved = new IncludeResolver(cl.ScriptsRoot!).Resolve(cl.ScriptPath!);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            Terminal.Error($"skua-runner: {e.Message}");
            return ExitCodes.CompileError;
        }
        CompileResult result = new ScriptCompiler().Compile(resolved, emit: true);
        Terminal.Diagnostics(result.Diagnostics.Where(d => d.Severity == "warning" && d.Id.StartsWith("SKUA", StringComparison.Ordinal))
                     .Concat(CompileReason.Report(result)).Select(d => d.ToString()));
        if (!result.Success)
        {
            Terminal.Error($"compile failed: {result.Errors.Count()} error(s)");
            return ExitCodes.CompileError;
        }
        Terminal.Print($"ok: {resolved.Main.Path} compiles ({resolved.Includes.Count} includes)");
        return ExitCodes.Finished;
    }
}

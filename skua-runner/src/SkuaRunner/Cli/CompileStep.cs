using Microsoft.CodeAnalysis;
using SkuaRunner.Compile;

namespace SkuaRunner.Cli;

/// <summary>
/// Compiling a script for a run, shared by run mode and --compile-only. Compiling runs no script code
/// (Roslyn only reads it), so it may happen before the sandbox, where the compile cache is still writable.
/// </summary>
internal static class CompileStep
{
    /// <summary>A compile: the assembly and the class to run, or the errors.</summary>
    internal sealed record Outcome(byte[]? Assembly, string? MainType, IReadOnlyList<string> Warnings, CompileResult? Errors, string? LoadError);

    public static Outcome Compile(ResolvedScript resolved)
    {
        CompileResult compiled = new ScriptCompiler().Compile(resolved);
        List<string> warnings = compiled.Diagnostics
            .Where(d => d.Severity == "warning" && d.Id.StartsWith("SKUA", StringComparison.Ordinal))
            .Select(d => d.ToString()).ToList();
        if (!compiled.Success)
            return new Outcome(null, null, warnings, compiled, null);
        try
        {
            return new Outcome(compiled.Assembly!, RunCommand.MainTypeName(compiled), warnings, null, null);
        }
        catch (RunCommand.ScriptLoadException e)
        {
            return new Outcome(null, null, warnings, null, e.Message);
        }
    }

    /// <summary>
    /// Fills the cache for this script if it is not there yet. Quiet: a script that does not compile is
    /// compiled again inside the run, which reports the errors to BeastQuest.
    /// </summary>
    public static void Precompile(string scriptPath, string scriptsRoot, string cacheDir)
    {
        try
        {
            ResolvedScript resolved = new IncludeResolver(scriptsRoot).Resolve(scriptPath);
            CompileCache cache = new(cacheDir);
            string key = CompileCache.Key(resolved);
            if (cache.TryGet(key) is not null)
                return;
            Outcome outcome = Compile(resolved);
            if (outcome.Assembly is byte[] assembly)
                cache.Put(key, assembly, outcome.MainType!, outcome.Warnings, _ => { });
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException)
        {
            // The run compiles again and reports what is wrong.
        }
    }

    /// <summary>
    /// --compile-only: resolve, compile and store in the cache; no host connection, no script code run.
    /// Exit 0 stored (or already there), 2 compile errors, 1 compiled but the cache could not be written.
    /// </summary>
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
        CompileCache cache = new(cl.CacheDir!);
        string key = CompileCache.Key(resolved);
        if (cache.TryGet(key) is not null)
        {
            Terminal.Print($"ok: {resolved.Main.Path} is in the compile cache");
            return ExitCodes.Finished;
        }
        Outcome outcome = Compile(resolved);
        Terminal.Diagnostics(outcome.Warnings);
        if (outcome.Errors is CompileResult failed)
        {
            Terminal.Diagnostics(CompileReason.Report(failed).Select(d => d.ToString()));
            Terminal.Error($"compile failed: {failed.Errors.Count()} error(s)");
            return ExitCodes.CompileError;
        }
        if (outcome.LoadError is string loadError)
        {
            Terminal.Error($"skua-runner: {loadError}");
            return ExitCodes.CompileError;
        }
        int code = ExitCodes.Finished;
        cache.Put(key, outcome.Assembly!, outcome.MainType!, outcome.Warnings, error =>
        {
            Terminal.Error($"skua-runner: {error}");
            code = ExitCodes.ScriptFailed;
        });
        if (code == ExitCodes.Finished)
            Terminal.Print($"ok: {resolved.Main.Path} compiled into the cache ({resolved.Includes.Count} includes)");
        return code;
    }
}

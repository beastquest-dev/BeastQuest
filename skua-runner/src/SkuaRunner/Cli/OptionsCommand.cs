using System.Globalization;
using System.Runtime.Loader;
using System.Text.Json;
using Skua.Core.Options;
using Skua.Core.Interfaces;
using SkuaRunner.Compile;
using SkuaRunner.Runtime;
using SkuaRunner.Runtime.Parts;

namespace SkuaRunner.Cli;

/// <summary>Script constructors run only after sandbox entry. No endpoint, subscription or script thread.</summary>
internal static class OptionsCommand
{
    public static int Execute(CommandLine cl)
    {
        try
        {
            Sandbox.Ensure(new SandboxPlan
            {
                DataDir = cl.DataDir, OptionsDir = cl.OptionsDir, WriteOptions = cl.SetJson is not null,
                ScriptsRoot = Path.GetFullPath(cl.ScriptsRoot!), CacheDir = cl.CacheDir,
            });
            DataDir.Prepare(cl.DataDir, cl.OptionsDir, writable: cl.SetJson is not null);
            Sandbox.PrepareHome();
            TextWriter output = Console.Out;
            Console.SetOut(TextWriter.Null);
            ResolvedScript resolved = new IncludeResolver(cl.ScriptsRoot!).Resolve(cl.ScriptPath!);
            CachedScript? hit = cl.CacheDir is string cache ? new CompileCache(cache).TryGet(CompileCache.Key(resolved)) : null;
            byte[] assembly;
            string main;
            if (hit is null)
            {
                CompileStep.Outcome result = CompileStep.Compile(resolved);
                if (result.Assembly is null)
                {
                    Terminal.Error(result.Errors?.Errors.FirstOrDefault()?.ToString() ?? result.LoadError ?? "Compilation failed");
                    return ExitCodes.CompileError;
                }
                assembly = result.Assembly;
                main = result.MainType!;
            }
            else
            {
                assembly = hit.Assembly;
                main = hit.MainType;
            }
            ScriptRuntime runtime = new(new RuntimeSettings
            {
                ScriptPath = cl.ScriptPath!, ScriptsRoot = cl.ScriptsRoot!, DataDir = cl.DataDir,
                OptionsDir = cl.OptionsDir, EchoLogs = false, AutoCancelDialogs = true,
            }, host: null);
            SkuaBot bot = new(runtime, string.Join("\n", resolved.AllSources.Select(s => s.Text)));
            ScriptServices.Install(bot);
            var loaded = AssemblyLoadContext.Default.LoadFromStream(new MemoryStream(assembly));
            var (script, _) = RunCommand.Instantiate(loaded, main);
            output.WriteLine(Describe(bot.ConfigImpl, script, cl.SetJson));
            return ExitCodes.Finished;
        }
        catch (SandboxException e)
        {
            Terminal.Error(e.Message);
            return ExitCodes.NoSandbox;
        }
        catch (Exception e) when (e is not OutOfMemoryException)
        {
            Terminal.Error($"Could not open script options: {e.GetBaseException().Message}");
            return ExitCodes.ScriptFailed;
        }
    }

    internal static string Describe(ConfigPart config, object script, string? json)
    {
        config.LoadFromScript(script);
        var fields = config.Options.Select(o => (Group: "Options", Option: o))
            .Concat(config.MultipleOptions.SelectMany(pair => pair.Value.Select(o => (Group: pair.Key, Option: o))))
            // Merge scripts repeat blank names for explanatory labels. Named
            // duplicates share one cfg key, which Config.Get resolves to the first.
            .Where(f => !f.Option.Transient && !string.IsNullOrWhiteSpace(f.Option.Name))
            .DistinctBy(f => (f.Group, f.Option.Name)).ToList();
        if (json is not null)
        {
            var byKey = fields.ToDictionary(f => $"{f.Group}:{f.Option.Name}", f => f.Option);
            using JsonDocument doc = JsonDocument.Parse(json);
            foreach (JsonProperty input in doc.RootElement.EnumerateObject())
            {
                if (!byKey.TryGetValue(input.Name, out IOption? option))
                    throw new ArgumentException("An option has changed. Open Options again.");
                config.OptionValues[option] = Validate(option, input.Value);
            }
            config.Save();
        }
        return JsonSerializer.Serialize(new
        {
            storage = config.Storage,
            preconfigure = script.GetType().GetField("DontPreconfigure")?.GetValue(script) is not true,
            saved = File.Exists(config.OptionsFile),
            options = fields.Select(f => new
            {
                group = f.Group, name = f.Option.Name, displayName = f.Option.DisplayName ?? "",
                description = f.Option.Description ?? "", type = Kind(f.Option.Type),
                enumValues = f.Option.Type.IsEnum ? Enum.GetNames(f.Option.Type) : Array.Empty<string>(),
                @default = f.Option.DefaultValue?.ToString() ?? "", value = f.Option.Type.IsEnum
                    ? config.GetDirect(f.Option).Replace(' ', '_') : config.GetDirect(f.Option),
            }),
        });
    }

    private static string Kind(Type type) => type.IsEnum ? "enum"
        : type == typeof(bool) ? "bool" : type == typeof(int) ? "int"
        : type == typeof(string) ? "string" : throw new ArgumentException($"Unsupported option type: {type.Name}");

    private static string Validate(IOption option, JsonElement input)
    {
        string value = input.ToString();
        return Kind(option.Type) switch
        {
            "bool" when bool.TryParse(value, out bool flag) => flag.ToString(),
            "int" when int.TryParse(value, NumberStyles.Integer, CultureInfo.InvariantCulture, out int n)
                => n.ToString(CultureInfo.InvariantCulture),
            "string" when input.ValueKind == JsonValueKind.String && value.IndexOfAny(['\r', '\n', '\0']) < 0 => value,
            "enum" when Enum.IsDefined(option.Type, value) => value,
            _ => throw new ArgumentException($"Invalid value for {option.DisplayName}."),
        };
    }
}

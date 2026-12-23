using SkuaRunner.Cli;
using SkuaRunner.Compile;
using Xunit.Abstractions;

namespace SkuaRunner.Tests;

/// <summary>
/// The pre-run inspection names reflection, dynamic loading, native code and process or network use as
/// risk, however the script reaches them: called, passed as a method group, read as a property, through a
/// using-static import, or late-bound through dynamic.
/// </summary>
public sealed class InspectorTests
{
    private readonly ITestOutputHelper _output;

    public InspectorTests(ITestOutputHelper output)
    {
        _output = output;
    }

    private const string RiskyScript = """
        using System;
        using System.Diagnostics;
        using System.Linq;
        using System.Linq.Expressions;
        using System.Net;
        using System.Net.Sockets;
        using System.Reflection;
        using System.Runtime.InteropServices;
        using System.Runtime.Loader;
        using Skua.Core.Interfaces;
        using static System.Diagnostics.Process;

        public class Risky
        {
            [DllImport("libc")] private static extern int getpid();

            public void ScriptMain(IScriptInterface bot)
            {
                // reflection
                Type t = Type.GetType("SkuaRunner.Runtime.NetworkGuard, skua-runner");
                FieldInfo f = t.GetField("_allowed", BindingFlags.NonPublic | BindingFlags.Static);
                f.SetValue(null, null);
                object o = Activator.CreateInstance(typeof(object));
                Action a = () => { };
                a.DynamicInvoke();
                // dynamic loading and code generation
                Assembly.Load(new byte[] { 0 });
                AssemblyLoadContext.Default.LoadFromAssemblyPath("/tmp/x.dll");
                var all = AppDomain.CurrentDomain.GetAssemblies();
                Expression<Func<int>> e = () => 1;
                var compiled = e.Compile();
                IntPtr lib = NativeLibrary.Load("libc");
                // process, through a method group and a using-static call
                Func<string, Process> start = Process.Start;
                Start("/usr/bin/true");
                // network, read as a property
                var proxy = System.Net.Http.HttpClient.DefaultProxy;
                var endpoint = new IPEndPoint(IPAddress.Loopback, 80);
                Dns.GetHostAddresses("example.invalid");
                // late bound
                dynamic d = bot;
                d.Player.Jump("Enter");
                bot.Log(nameof(Process.Start));
            }
        }
        """;

    [Fact]
    public void Reflection_loading_native_process_and_network_use_are_risks()
    {
        (string root, string path) = Harness.WriteScript("Risky.cs", RiskyScript);
        ResolvedScript resolved = new IncludeResolver(root).Resolve(path);
        CompileResult compiled = new ScriptCompiler().Compile(resolved, emit: false);

        List<Finding> findings = Inspector.Inspect(compiled);
        foreach (Finding f in findings)
            _output.WriteLine($"{(f.Risk ? "RISK " : "     ")}{f.Kind,-12} {f.Line,3}: {f.What}");

        void Risk(string kind, string what)
            => Assert.True(findings.Any(f => f.Risk && f.Kind == kind && f.What == what), $"no {kind} risk named \"{what}\"");

        Risk("native", "DllImport(\"libc\")");
        Risk("native", "extern method getpid");
        Risk("reflection", "Type.GetType");
        Risk("reflection", "Type.GetField");
        Risk("reflection", "FieldInfo.SetValue");
        Risk("reflection", "Activator.CreateInstance");
        Risk("reflection", "Delegate.DynamicInvoke");
        Risk("loading", "Assembly.Load");
        Risk("loading", "AssemblyLoadContext.LoadFromAssemblyPath");
        Risk("loading", "AssemblyLoadContext.Default");
        Risk("loading", "AppDomain.GetAssemblies");
        Risk("loading", "AppDomain.CurrentDomain");
        Risk("loading", "Expression.Compile");
        Risk("native", "NativeLibrary.Load");
        Risk("process", "Process.Start (method group)");
        Risk("process", "Process.Start");
        Risk("network", "HttpClient.DefaultProxy");
        Risk("network", "Dns.GetHostAddresses");
        Risk("dynamic", "late-bound call d.Player.Jump");
        Risk("dynamic", "late-bound member d.Player");
        // nameof(Process.Start) names the method without touching it.
        int nameofLine = RiskyScript.Split('\n').ToList().FindIndex(l => l.Contains("nameof(", StringComparison.Ordinal)) + 1;
        Assert.DoesNotContain(findings, f => f.Line == nameofLine);
        // One finding per thing per line.
        Assert.Equal(findings.Count, findings.Distinct().Count());
    }
}

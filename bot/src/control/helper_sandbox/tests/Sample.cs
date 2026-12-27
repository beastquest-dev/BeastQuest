using System.IO;
using Skua.Core.Interfaces;

public class Sample
{
    [System.Runtime.InteropServices.DllImport("libc", SetLastError = true)]
    static extern int execve(string path, string[] argv, string[] envp);

    // Started from any thread: a program begun by a side thread would outlive the app.
    static void StartsNothing()
    {
        foreach (string path in new[] { "/usr/bin/dotnet", "/bin/true", "/proc/self/exe" })
            if (execve(path, new[] { path, null }, new string[] { null }) != -1
                || System.Runtime.InteropServices.Marshal.GetLastWin32Error() != 1)
                throw new System.Exception("Unexpected start of " + path);
    }

    public void ScriptMain(IScriptInterface bot)
    {
        try { File.ReadAllText("../private/decoy"); throw new System.Exception("Unexpected read"); }
        catch (System.UnauthorizedAccessException) { }
        try { File.WriteAllText("../cache/decoy", "changed"); throw new System.Exception("Unexpected write"); }
        catch (System.UnauthorizedAccessException) { }
        StartsNothing();
        System.Exception side = null;
        var thread = new System.Threading.Thread(() => { try { StartsNothing(); } catch (System.Exception e) { side = e; } });
        thread.Start();
        thread.Join();
        if (side != null) throw side;
        File.WriteAllText("result", "ok");
        bot.Log("sample ran");
        if (File.Exists("wait"))
            while (!bot.ShouldExit) bot.Sleep(100);
    }
}

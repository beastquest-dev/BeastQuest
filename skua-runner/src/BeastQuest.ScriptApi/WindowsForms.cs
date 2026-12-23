using System.Drawing;

// The few Windows Forms names community scripts mention, so that they compile outside Windows. No window ever opens.
namespace System.Windows.Forms;

public class Control : IDisposable
{
    public event EventHandler? Paint { add { } remove { } }
    public ControlCollection Controls { get; } = new();
    public DockStyle Dock { get; set; }
    public Color ForeColor { get; set; }
    public Color BackColor { get; set; }
    public string Text { get; set; } = string.Empty;
    public Size Size { get; set; }

    public object? Invoke(Delegate method) => method.DynamicInvoke();

    public void Dispose() => GC.SuppressFinalize(this);
}

public class ControlCollection
{
    public void Add(Control control) { }
}

public class Form : Control
{
    public event EventHandler? Shown { add { } remove { } }
    public FormStartPosition StartPosition { get; set; }
    public FormBorderStyle FormBorderStyle { get; set; }
    public bool MaximizeBox { get; set; }
    public bool MinimizeBox { get; set; }

    public void Close() { }
}

public class ProgressBar : Control
{
    public int Minimum { get; set; }
    public int Maximum { get; set; } = 100;
    public int Value { get; set; }
    public ProgressBarStyle Style { get; set; }
}

public delegate void MethodInvoker();

public static class Application
{
    public static void Run(Form form) { }
}

public static class MessageBox
{
    /// <summary>Nothing is shown, so nothing is answered.</summary>
    public static DialogResult Show(string text, string caption, MessageBoxButtons buttons, MessageBoxIcon icon) => DialogResult.None;
}

public enum DialogResult
{
    None = 0,
    Yes = 6,
}

public enum MessageBoxButtons
{
    OK = 0,
    YesNo = 4,
}

public enum MessageBoxIcon
{
    Question = 32,
    Information = 64,
}

public enum FormStartPosition
{
    CenterScreen = 1,
}

public enum FormBorderStyle
{
    FixedDialog = 3,
}

public enum DockStyle
{
    Top = 1,
}

public enum ProgressBarStyle
{
    Continuous = 1,
}

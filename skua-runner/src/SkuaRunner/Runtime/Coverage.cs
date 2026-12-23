namespace SkuaRunner.Runtime;

/// <summary>
/// Marks a runtime class as the implementation of a script API interface. The coverage generator writes a
/// throwing stub for every member the class leaves out and records each member in <see cref="CoverageTable"/>.
/// </summary>
[AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
internal sealed class CoverMembersOfAttribute : Attribute
{
    public CoverMembersOfAttribute(Type contract) => Contract = contract;
    public Type Contract { get; }
}

/// <summary>The member works, with a difference. The note says what differs.</summary>
[AttributeUsage(AttributeTargets.Method | AttributeTargets.Property | AttributeTargets.Event)]
internal sealed class PartialAttribute : Attribute
{
    public PartialAttribute(string note) => Note = note;
    public string Note { get; }
}

/// <summary>Why a member is left unimplemented on purpose; shown in COVERAGE.md.</summary>
[AttributeUsage(AttributeTargets.Class, AllowMultiple = true)]
internal sealed class MissingNoteAttribute : Attribute
{
    public MissingNoteAttribute(string member, string why)
    {
        Member = member;
        Why = why;
    }

    public string Member { get; }
    public string Why { get; }
}

internal enum CoverageStatus
{
    /// <summary>Implemented by the runner.</summary>
    Implemented,
    /// <summary>Implemented, with a documented difference.</summary>
    Partial,
    /// <summary>The interface's own body runs; it is built on other members.</summary>
    Default,
    /// <summary>Throws "not supported yet: IScriptX.Member".</summary>
    Missing,
}

internal sealed record CoverageRow(string Root, string Interface, string Member, string Kind, CoverageStatus Status, string? Note);

internal static partial class CoverageTable
{
}

/// <summary>The exception every unimplemented member throws.</summary>
public sealed class NotSupportedYetException : NotSupportedException
{
    public NotSupportedYetException(string member)
        : base($"not supported yet: {member}")
    {
        MemberName = member;
    }

    public string MemberName { get; }
}

public static class Unsupported
{
    /// <summary>
    /// Set by the runtime so every unsupported call is logged even if a script catches the exception.
    /// The argument is the member name, such as "IScriptAuto.StartAutoAttack()".
    /// </summary>
    public static Action<string>? Reporter { get; set; }

    public static NotSupportedYetException Member(string member)
    {
        NotSupportedYetException e = new(member);
        Reporter?.Invoke(member);
        return e;
    }
}

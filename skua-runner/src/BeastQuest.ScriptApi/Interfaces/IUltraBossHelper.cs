namespace Skua.Core.Interfaces;

/// <summary>Pauses attacks while a boss reflects damage.</summary>
public interface IUltraBossHelper
{
    /// <summary>From now on, stop attacking while the boss has its counter attack up and go on when it fades.</summary>
    void EnableCounterAttack();

    /// <summary>Turns that off.</summary>
    void DisableCounterAttack();
}

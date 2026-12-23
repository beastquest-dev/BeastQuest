namespace Skua.Core.Interfaces;

/// <summary>Raw packets.</summary>
public interface IScriptSend
{
    /// <summary>Sends a raw packet to the server, for example "%xt%zm%cmd%room%...%".</summary>
    void Packet(string packet, string type = "String");

    /// <summary>Feeds a packet to the game as if the server sent it. type is "str" or "json".</summary>
    void ClientPacket(string packet, string type = "str");

    /// <summary>Shows a server-channel chat line on this screen only.</summary>
    void ClientServer(string message, string sentBy = "Skua");

    /// <summary>Same, on the moderator channel.</summary>
    void ClientModerator(string message, string sentBy = "Skua");
}

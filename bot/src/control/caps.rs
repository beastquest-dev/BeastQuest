//! Who a control connection is (`Role`) and what it may do (`Caps`). The server holds both;
//! a client never sets or raises them.

use std::fmt;

/// The kind of program on the other end of a control connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    /// An AI agent, the CLI or the MCP server.
    Agent,
    /// A script helper (the Skua C# runner).
    Script,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Agent => "agent",
            Role::Script => "script",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "agent" => Some(Role::Agent),
            "script" => Some(Role::Script),
            _ => None,
        }
    }
}

/// One thing a connection may do. See `docs/CONTROL-PROTOCOL.md` section 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Cap {
    Read,
    Act,
    PacketsRead,
    Script,
    Shop,
    Trade,
    Bank,
    PacketSend,
    Plugins,
}

impl Cap {
    pub const ALL: [Cap; 9] = [
        Cap::Read,
        Cap::Act,
        Cap::PacketsRead,
        Cap::Script,
        Cap::Shop,
        Cap::Trade,
        Cap::Bank,
        Cap::PacketSend,
        Cap::Plugins,
    ];

    /// The capabilities the owner's "Allow risky actions" switch adds for agents.
    pub const RISKY: [Cap; 5] = [Cap::Shop, Cap::Trade, Cap::Bank, Cap::PacketSend, Cap::Plugins];

    pub fn as_str(self) -> &'static str {
        match self {
            Cap::Read => "read",
            Cap::Act => "act",
            Cap::PacketsRead => "packets.read",
            Cap::Script => "script",
            Cap::Shop => "shop",
            Cap::Trade => "trade",
            Cap::Bank => "bank",
            Cap::PacketSend => "packet.send",
            Cap::Plugins => "plugins",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Cap::ALL.into_iter().find(|c| c.as_str() == s)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }

    pub fn is_risky(self) -> bool {
        Cap::RISKY.contains(&self)
    }
}

impl fmt::Display for Cap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A set of capabilities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Caps(u16);

impl Caps {
    pub const fn empty() -> Self {
        Caps(0)
    }

    pub fn of(caps: &[Cap]) -> Self {
        caps.iter().fold(Caps::empty(), |acc, c| acc.with(*c))
    }

    /// What an agent connection gets before the owner's risky switch.
    pub fn agent_default() -> Self {
        Caps::of(&[Cap::Read, Cap::Act, Cap::PacketsRead])
    }

    /// What a helper the app launched gets when the owner approved nothing risky.
    pub fn helper_default() -> Self {
        Caps::of(&[Cap::Read, Cap::Act, Cap::PacketsRead, Cap::Script])
    }

    #[must_use]
    pub fn with(self, cap: Cap) -> Self {
        Caps(self.0 | cap.bit())
    }

    #[must_use]
    pub fn without(self, cap: Cap) -> Self {
        Caps(self.0 & !cap.bit())
    }

    #[must_use]
    pub fn union(self, other: Caps) -> Self {
        Caps(self.0 | other.0)
    }

    pub fn has(self, cap: Cap) -> bool {
        self.0 & cap.bit() != 0
    }

    pub fn list(self) -> Vec<Cap> {
        Cap::ALL.into_iter().filter(|c| self.has(*c)).collect()
    }

    pub fn names(self) -> Vec<&'static str> {
        self.list().into_iter().map(Cap::as_str).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_round_trip_and_defaults_hold_nothing_risky() {
        for cap in Cap::ALL {
            assert_eq!(Cap::parse(cap.as_str()), Some(cap));
        }
        for caps in [Caps::agent_default(), Caps::helper_default()] {
            assert!(caps.list().iter().all(|c| !c.is_risky()), "{caps:?}");
        }
        assert!(!Caps::agent_default().has(Cap::Script));
        let all = Caps::of(&Cap::ALL);
        assert_eq!(all.list().len(), Cap::ALL.len());
        assert!(!all.without(Cap::Shop).has(Cap::Shop));
    }
}

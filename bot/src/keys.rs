//! Platform-agnostic virtual keyboard keys used by on-screen floating key buttons
//! and host input dispatchers (Android & Desktop).

/// Key press lifecycle emitted by a virtual button interaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPressPhase {
    Down,
    Up,
    Tap,
}

/// Queued virtual key event ready to be dispatched to the active Flash `Player`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualKeyAction {
    pub key: VirtualKey,
    pub phase: KeyPressPhase,
}

/// Keyboard keys supported by floating virtual buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VirtualKey {
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Digit0,
    Space,
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    LetterA,
    LetterB,
    LetterC,
    LetterD,
    LetterE,
    LetterF,
    LetterG,
    LetterH,
    LetterI,
    LetterJ,
    LetterK,
    LetterL,
    LetterM,
    LetterN,
    LetterO,
    LetterP,
    LetterQ,
    LetterR,
    LetterS,
    LetterT,
    LetterU,
    LetterV,
    LetterW,
    LetterX,
    LetterY,
    LetterZ,
}

impl VirtualKey {
    /// Ordered list of all selectable virtual keys.
    pub const ALL: &'static [Self] = &[
        Self::Digit1,
        Self::Digit2,
        Self::Digit3,
        Self::Digit4,
        Self::Digit5,
        Self::Digit6,
        Self::Digit7,
        Self::Digit8,
        Self::Digit9,
        Self::Digit0,
        Self::Space,
        Self::Enter,
        Self::Escape,
        Self::Tab,
        Self::Backspace,
        Self::Delete,
        Self::ArrowUp,
        Self::ArrowDown,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::F1,
        Self::F2,
        Self::F3,
        Self::F4,
        Self::F5,
        Self::F6,
        Self::F7,
        Self::F8,
        Self::F9,
        Self::F10,
        Self::F11,
        Self::F12,
        Self::LetterA,
        Self::LetterB,
        Self::LetterC,
        Self::LetterD,
        Self::LetterE,
        Self::LetterF,
        Self::LetterG,
        Self::LetterH,
        Self::LetterI,
        Self::LetterJ,
        Self::LetterK,
        Self::LetterL,
        Self::LetterM,
        Self::LetterN,
        Self::LetterO,
        Self::LetterP,
        Self::LetterQ,
        Self::LetterR,
        Self::LetterS,
        Self::LetterT,
        Self::LetterU,
        Self::LetterV,
        Self::LetterW,
        Self::LetterX,
        Self::LetterY,
        Self::LetterZ,
    ];

    /// Canonical identifier stored in configuration files.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Digit1 => "1",
            Self::Digit2 => "2",
            Self::Digit3 => "3",
            Self::Digit4 => "4",
            Self::Digit5 => "5",
            Self::Digit6 => "6",
            Self::Digit7 => "7",
            Self::Digit8 => "8",
            Self::Digit9 => "9",
            Self::Digit0 => "0",
            Self::Space => "Space",
            Self::Enter => "Enter",
            Self::Escape => "Escape",
            Self::Tab => "Tab",
            Self::Backspace => "Backspace",
            Self::Delete => "Delete",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::LetterA => "A",
            Self::LetterB => "B",
            Self::LetterC => "C",
            Self::LetterD => "D",
            Self::LetterE => "E",
            Self::LetterF => "F",
            Self::LetterG => "G",
            Self::LetterH => "H",
            Self::LetterI => "I",
            Self::LetterJ => "J",
            Self::LetterK => "K",
            Self::LetterL => "L",
            Self::LetterM => "M",
            Self::LetterN => "N",
            Self::LetterO => "O",
            Self::LetterP => "P",
            Self::LetterQ => "Q",
            Self::LetterR => "R",
            Self::LetterS => "S",
            Self::LetterT => "T",
            Self::LetterU => "U",
            Self::LetterV => "V",
            Self::LetterW => "W",
            Self::LetterX => "X",
            Self::LetterY => "Y",
            Self::LetterZ => "Z",
        }
    }

    /// Parses a key identifier (matches [`Self::id`] or [`Self::display_name`] case-insensitively).
    pub fn from_id(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL.iter().copied().find(|k| {
            k.id().eq_ignore_ascii_case(trimmed) || k.display_name().eq_ignore_ascii_case(trimmed)
        })
    }

    /// Human-readable name displayed in selectors.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ArrowUp => "Arrow Up",
            Self::ArrowDown => "Arrow Down",
            Self::ArrowLeft => "Arrow Left",
            Self::ArrowRight => "Arrow Right",
            _ => self.id(),
        }
    }

    /// Compact default caption used on newly created floating buttons.
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Space => "SPC",
            Self::Enter => "ENT",
            Self::Escape => "ESC",
            Self::Tab => "TAB",
            Self::Backspace => "BS",
            Self::Delete => "DEL",
            Self::ArrowUp => "↑",
            Self::ArrowDown => "↓",
            Self::ArrowLeft => "←",
            Self::ArrowRight => "→",
            _ => self.id(),
        }
    }
}

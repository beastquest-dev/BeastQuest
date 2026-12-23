//! Ruffle's log file name choice (Preferences). BeastQuest keeps one log per session instead
//! (see `session_log`), so the choice is kept in the preferences but names no file.

use std::str::FromStr;

#[derive(Copy, Clone, Hash, Eq, PartialEq, Debug, Default)]
pub enum FilenamePattern {
    #[default]
    SingleFile,
    WithTimestamp,
}

impl FromStr for FilenamePattern {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "single_file" => Ok(FilenamePattern::SingleFile),
            "with_timestamp" => Ok(FilenamePattern::WithTimestamp),
            _ => Err(()),
        }
    }
}

impl FilenamePattern {
    pub fn as_str(self) -> &'static str {
        match self {
            FilenamePattern::SingleFile => "single_file",
            FilenamePattern::WithTimestamp => "with_timestamp",
        }
    }
}

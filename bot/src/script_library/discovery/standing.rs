//! Which scripts have shown they work: runs on this Mac first, then how lately the author
//! changed them. Used for order and for plain reasons beside a script; never for approval.
use super::*;
use crate::engine::run_record::{RunOutcome, RunRecord};
use chrono::{Datelike, NaiveDate};
use serde::Deserialize;
use std::path::Path;

/// One row of the optional local ratings file. Other fields in it are ignored.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Rating {
    /// The library path, as the index has it.
    pub path: String,
    /// The author's last change, `YYYY-MM-DD`.
    #[serde(default)]
    pub last: Option<String>,
    #[serde(default)]
    pub problems: u32,
}

/// Reads the ratings file. A missing or unreadable file is no ratings.
pub fn load_ratings(path: &Path) -> Vec<Rating> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let ok = path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= LIMIT);
    if !ok {
        return Vec::new();
    }
    let rows = crate::script_library::files::read_limited(path, LIMIT)
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<serde_json::Value>>(&b).ok())
        .unwrap_or_default();
    rows.into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

/// The ratings file on this Mac. It is optional, and local: nothing ships or uploads it.
pub fn ratings_path() -> std::path::PathBuf {
    crate::privacy::data_dir().join("script-ratings.json")
}

/// "12 min ago" for a run record's end time; `None` when it does not read as a time.
pub fn ago(ended_at: &str) -> Option<String> {
    ago_at(ended_at, chrono::Utc::now())
}

fn ago_at(ended_at: &str, now: chrono::DateTime<chrono::Utc>) -> Option<String> {
    let then = chrono::DateTime::parse_from_rfc3339(ended_at).ok()?;
    let mins = now.signed_duration_since(then).num_minutes().max(0);
    Some(match mins {
        0 => "just now".into(),
        1..60 => format!("{mins} min ago"),
        60..1440 => format!("{} h ago", mins / 60),
        1440..2880 => "yesterday".into(),
        _ => format!("{} days ago", mins / 1440),
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Standing {
    /// Its last run on this Mac finished.
    Worked,
    /// Changed by its author in the last 90 days.
    Recent(NaiveDate),
    /// Changed by its author earlier this year.
    ThisYear(NaiveDate),
    #[default]
    Unknown,
    /// Players reported problems with it.
    Reported,
    /// Its last run on this Mac failed.
    Failed,
}

impl Standing {
    pub fn rank(self) -> u8 {
        match self {
            Self::Worked => 0,
            Self::Recent(_) => 1,
            Self::ThisYear(_) => 2,
            Self::Unknown => 3,
            Self::Reported | Self::Failed => 4,
        }
    }

    /// Good enough to be put forward first.
    pub fn proven(self) -> bool {
        self.rank() <= 2
    }

    pub fn trouble(self) -> bool {
        self.rank() == 4
    }

    /// The reason beside a script, from facts only.
    pub fn reason(self) -> Option<String> {
        match self {
            Self::Worked => Some("Worked here".into()),
            Self::Recent(d) | Self::ThisYear(d) => Some(d.format("Updated %b %Y").to_string()),
            Self::Unknown => None,
            Self::Reported => Some("Players reported problems".into()),
            Self::Failed => Some("Failed last time here".into()),
        }
    }
}

/// A standing for every library entry, by index.
#[derive(Clone, Debug, Default)]
pub struct Standings(Vec<Standing>);

impl Standings {
    /// Standings as of today, on this Mac's calendar.
    pub fn now(lib: &Library, ratings: &[Rating], runs: &[RunRecord]) -> Self {
        Self::new(lib, ratings, runs, chrono::Local::now().date_naive())
    }

    /// `runs` is newest first, as the run store returns it.
    pub fn new(lib: &Library, ratings: &[Rating], runs: &[RunRecord], today: NaiveDate) -> Self {
        let mut by_path: HashMap<&str, usize> = HashMap::new();
        let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, e) in lib.entries.iter().enumerate() {
            by_path.insert(&e.entry.path, i);
            let name = if e.entry.format == ScriptFormat::Chain { &e.entry.title } else { plain::file_name(&e.entry) };
            by_file.entry(name).or_default().push(i);
        }
        let mut all = vec![Standing::default(); lib.entries.len()];
        for r in ratings {
            let Some(&i) = by_path.get(r.path.as_str()) else { continue };
            let date = r.last.as_deref().and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
            all[i] = match date {
                _ if r.problems > 0 => Standing::Reported,
                Some(d) if d <= today && (today - d).num_days() <= 90 => Standing::Recent(d),
                Some(d) if d <= today && d.year() == today.year() => Standing::ThisYear(d),
                _ => Standing::Unknown,
            };
        }
        let mut told = HashSet::new();
        for run in runs {
            let standing = match run.outcome {
                RunOutcome::Finished => Standing::Worked,
                RunOutcome::Error | RunOutcome::StallGaveUp | RunOutcome::DataProblem => Standing::Failed,
                // Stopped by the owner, or never started, or a lost connection: says nothing about the script.
                _ => continue,
            };
            if let Some(i) = Self::entry_of(lib, &by_file, run)
                && told.insert(i)
            {
                all[i] = standing;
            }
        }
        Self(all)
    }

    /// A record holds a file name, not a folder. When two library files share it, only a
    /// matching approval says which one ran; otherwise the run counts for neither.
    fn entry_of(lib: &Library, by_file: &HashMap<&str, Vec<usize>>, run: &RunRecord) -> Option<usize> {
        match by_file.get(run.name.as_str())?.as_slice() {
            [one] => Some(*one),
            many => {
                let key = run.approval.as_deref()?;
                let mut same = many.iter().filter(|i| {
                    lib.entries[**i].entry.sha256.to_ascii_lowercase().starts_with(key)
                });
                same.next().copied().filter(|_| same.next().is_none())
            }
        }
    }

    pub fn of(&self, idx: usize) -> Standing {
        self.0.get(idx).copied().unwrap_or_default()
    }
}

/// The library entry a run record is about, when its name fits only one (see
/// [`Standings::new`]). A quest chain's record carries the chain's name, not the file's.
pub fn entry_of_run(lib: &Library, run: &RunRecord) -> Option<usize> {
    let mut by_file: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, e) in lib.entries.iter().enumerate() {
        let chain = e.entry.format == ScriptFormat::Chain && e.entry.title == run.name;
        if chain || plain::file_name(&e.entry) == run.name {
            by_file.entry(&run.name).or_default().push(i);
        }
    }
    Standings::entry_of(lib, &by_file, run)
}

impl Catalog {
    /// The order inside one goal: what has shown it works, then scripts made for that one thing
    /// before ones that touch many. Ties keep the order they had.
    pub fn best_first(&self, groups: &mut [Group], standings: &Standings) {
        for group in groups.iter_mut() {
            group.versions.sort_by_key(|i| match standings.of(*i) {
                Standing::Worked => 0,
                s if s.trouble() => 2,
                _ => 1,
            });
        }
        groups.sort_by_key(|g| {
            g.versions
                .first()
                .map_or((u8::MAX, 0), |i| (standings.of(*i).rank(), self.guides[*i].goals.len()))
        });
    }

    /// The entry to put forward for a goal, from groups already in [`Self::best_first`] order.
    pub fn recommended(&self, groups: &[Group], standings: &Standings) -> Option<usize> {
        groups
            .iter()
            .filter_map(|g| g.versions.first().copied())
            .find(|i| standings.of(*i).proven() && self.guides[*i].recommendable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_read_plainly_and_bad_times_say_nothing() {
        let now = "2026-12-21T12:00:00Z".parse().unwrap();
        let ago = |s| ago_at(s, now);
        assert_eq!(ago("2026-12-21T11:59:40Z").as_deref(), Some("just now"));
        assert_eq!(ago("2026-12-21T11:47:30Z").as_deref(), Some("12 min ago"));
        assert_eq!(ago("2026-12-21T07:00:00Z").as_deref(), Some("5 h ago"));
        assert_eq!(ago("2026-12-20T07:00:00Z").as_deref(), Some("yesterday"));
        assert_eq!(ago("2026-12-11T12:00:00Z").as_deref(), Some("10 days ago"));
        assert_eq!(ago("2027-01-01T00:00:00Z").as_deref(), Some("just now"), "a clock set back");
        assert_eq!(ago("soon"), None);
    }
}

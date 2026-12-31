//! How long gold and reputations really took one character. Every farm that paid adds the time it
//! was played and what it gave, and the plan's times come from nothing else.

use super::plan::{Plan, State, Step, Target, leveling_title};
use super::rank_starts_at;
use super::scan::Scan;
use crate::engine::spend::AccountKey;
use super::strength::Memory;
use crate::script_library::files::{read_text_limited, replace_file};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const FORMAT: &str = "beastquest-aio-times";
const VERSION: u32 = 1;
const MAX_BYTES: u64 = 256 * 1024;
/// Less play than this is too little to tell a time from.
const NEEDS_SECS: u64 = 2 * 60;
/// Past this much play the old part counts half, so the time follows a character that got stronger.
const KEEP_SECS: u64 = 4 * 60 * 60;

/// What a farm was played for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counted {
    Gold,
    Reputation(i32),
}

/// Time played and what it gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Paid {
    seconds: u64,
    gained: u64,
}

impl Paid {
    fn add(&mut self, seconds: u64, gained: u64) {
        self.seconds = self.seconds.saturating_add(seconds);
        self.gained = self.gained.saturating_add(gained);
        while self.seconds > KEEP_SECS {
            self.seconds /= 2;
            self.gained /= 2;
        }
    }

    /// Minutes for `left` more, rounded up.
    fn minutes(self, left: i64) -> Option<u32> {
        let left = u128::from(u64::try_from(left).ok()?);
        if self.seconds < NEEDS_SECS || self.gained == 0 {
            return None;
        }
        let minutes = (left * u128::from(self.seconds)).div_ceil(u128::from(self.gained) * 60);
        u32::try_from(minutes).ok()
    }
}

#[derive(Serialize, Deserialize)]
struct SavedFile {
    format: String,
    version: u32,
    #[serde(default)]
    gold: Paid,
    #[serde(default)]
    reputations: BTreeMap<i32, Paid>,
    #[serde(default)]
    memory: Memory,
}

/// One character's measured times.
#[derive(Clone, Debug)]
pub struct TimeBook {
    path: PathBuf,
    /// The file is from a newer version or could not be opened, so it is left as it is.
    read_only: bool,
    /// Why the file could not be read, when that and not a newer version made it read-only.
    unread: Option<String>,
    gold: Paid,
    reputations: BTreeMap<i32, Paid>,
    /// Monsters seen, the damage done to them, and what each farm paid.
    pub memory: Memory,
}

/// The time book held for the length of a run, so that the file is read once and everything
/// that writes it writes the same numbers.
#[derive(Default)]
pub struct Kept(Mutex<Option<(String, TimeBook)>>);

impl Kept {
    /// `open` is asked only when `login` is not the one whose book is held.
    pub fn with<T>(
        &self,
        login: &str,
        open: impl FnOnce() -> Result<TimeBook, String>,
        use_book: impl FnOnce(&mut TimeBook) -> T,
    ) -> Result<T, String> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // A book that could not be read is opened again, so one read error does not lose a run.
        let (login, mut book) = match held.take() {
            Some(known) if known.0 == login && known.1.unread.is_none() => known,
            _ => (login.to_owned(), open()?),
        };
        let used = use_book(&mut book);
        *held = Some((login, book));
        Ok(used)
    }
}

impl TimeBook {
    /// The times of the character that logs in as `login`.
    pub fn of_login(login: &str) -> Result<Self, String> {
        let (dir, spend) = super::goals::folder();
        Ok(Self::open(&dir, &spend.account_key(login)?))
    }

    /// `data_dir` is the settings folder. A damaged file counts as no times yet: they are
    /// measured again.
    pub fn open(data_dir: &Path, character: &AccountKey) -> Self {
        let path = data_dir.join("aio").join(format!("times-{}.json", character.as_str()));
        let empty = |read_only| Self {
            path: path.clone(),
            read_only,
            unread: None,
            gold: Paid::default(),
            reputations: BTreeMap::new(),
            memory: Memory::default(),
        };
        let text = match read_text_limited(&path, MAX_BYTES) {
            Ok(text) => text,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::InvalidData) => {
                return empty(false);
            }
            Err(e) => return Self { unread: Some(e.to_string()), ..empty(true) },
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return empty(false);
        };
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        if version.is_some_and(|v| v > u64::from(VERSION)) {
            return empty(true);
        }
        match serde_json::from_value::<SavedFile>(value) {
            Ok(mut file) if file.format == FORMAT => {
                file.memory.bound();
                let SavedFile { gold, reputations, memory, .. } = file;
                Self { gold, reputations, memory, ..empty(false) }
            }
            _ => empty(false),
        }
    }

    /// Adds one farm's time and saves it. A farm that paid nothing says nothing about the time.
    pub fn add(&mut self, what: Counted, gained: i64, played: Duration) -> Result<(), String> {
        let gained = u64::try_from(gained).unwrap_or(0);
        if gained == 0 || played.as_secs() == 0 {
            return Ok(());
        }
        let paid = match what {
            Counted::Gold => &mut self.gold,
            Counted::Reputation(id) => self.reputations.entry(id).or_default(),
        };
        paid.add(played.as_secs(), gained);
        self.save()
    }

    pub fn save(&self) -> Result<(), String> {
        if let Some(why) = &self.unread {
            return Err(format!("the measured times could not be read, so they are not saved: {why}"));
        }
        if self.read_only {
            return Ok(());
        }
        let file = SavedFile {
            format: FORMAT.into(),
            version: VERSION,
            gold: self.gold,
            reputations: self.reputations.clone(),
            memory: self.memory.clone(),
        };
        let failed = |e: String| format!("the measured times could not be saved: {e}");
        let text = serde_json::to_string_pretty(&file).map_err(|e| failed(e.to_string()))?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| failed(e.to_string()))?;
        }
        replace_file(&self.path, text.as_bytes()).map_err(|e| failed(e.to_string()))
    }

    /// Minutes until `target` is reached from here, or `None` when nothing measured says so.
    fn minutes(&self, target: &Target, scan: &Scan) -> Option<u32> {
        match target {
            Target::Gold { amount } => self.gold.minutes(amount - scan.gold.known()?),
            Target::Reputation { id, rank } => {
                let points = scan.points_in(*id)?;
                self.reputations.get(id)?.minutes(rank_starts_at(*rank) - points)
            }
            _ => None,
        }
    }

    /// Puts the measured times into a plan.
    pub fn fill(&self, plan: &mut Plan, scan: &Scan) {
        for step in &mut plan.steps {
            if let Some(minutes) = self.minutes(&step.target, scan) {
                step.time.takes = Some(minutes);
                step.not_known.retain(|what| *what != "the time it takes");
            }
        }
    }

    /// Shows the leveling a run adds: goals found too strong go last, each new level they wait
    /// for with its own step before them. Nothing times leveling yet, so those steps have no time.
    pub fn add_leveling(&self, plan: &mut Plan, scan: &Scan) {
        let Some(&level) = scan.level.known() else { return };
        let (mut waiting, mut steps) = (Vec::new(), Vec::new());
        for step in plan.steps.drain(..) {
            let playable = !matches!(step.state, State::Blocked(_)) && !matches!(step.target, Target::Level { .. });
            match self.memory.waiting(&step.title, level).filter(|_| playable) {
                Some((until, _)) => waiting.push((until, step)),
                None => steps.push(step),
            }
        }
        waiting.sort_by_key(|(until, _)| *until);
        let mut reached = steps
            .iter()
            .filter(|s| !matches!(s.state, State::Blocked(_)))
            .filter_map(|s| if let Target::Level { level } = s.target { Some(level) } else { None })
            .max()
            .unwrap_or(level);
        for (until, step) in waiting {
            if until > reached {
                reached = until;
                steps.push(Step {
                    sources: Vec::new(),
                    target: Target::Level { level: until },
                    title: leveling_title(until, &step.title),
                    wanted: false,
                    state: State::Ready,
                    why: vec![format!("{} is too strong until then", step.title)],
                    time: Default::default(),
                    not_known: vec!["the time it takes"],
                });
            }
            steps.push(step);
        }
        plan.steps = steps;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aio::Reading;
    use crate::aio::facts::CsvFacts;
    use crate::aio::goals::{GoalKind, Goals};
    use crate::aio::plan::plan;
    use crate::script_library::chain::QuestChain;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_kept_book_is_read_once_and_every_writer_keeps_the_others_numbers() {
        let dir = std::env::temp_dir().join(format!("bq-kept-{}", std::process::id()));
        let key = AccountKey::try_from("0123456789abcdef".repeat(4)).unwrap();
        let (kept, mut opened) = (Kept::default(), 0);
        let mut book = |use_book: &dyn Fn(&mut TimeBook) -> Result<(), String>| {
            let open = || {
                opened += 1;
                Ok(TimeBook::open(&dir, &key))
            };
            kept.with("hero", open, |b| use_book(b)).unwrap().unwrap();
        };
        book(&|b| {
            b.memory.farm_paid("farm", 15, secs(60), 100);
            b.save()
        });
        book(&|b| b.add(Counted::Gold, 500, secs(300)));
        book(&|b| {
            b.memory.farm_paid("other", 15, secs(60), 100);
            b.save()
        });
        assert_eq!(opened, 1);
        let saved = std::fs::read_to_string(TimeBook::open(&dir, &key).path).unwrap();
        assert!(saved.contains("\"farm\"") && saved.contains("\"other\""), "{saved}");
        assert!(saved.contains("500"), "{saved}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_time_needs_two_minutes_of_play_and_what_is_left() {
        let mut paid = Paid::default();
        paid.add(119, 1000);
        assert_eq!(paid.minutes(1000), None);
        paid.add(1, 200);
        assert_eq!(paid.minutes(1200), Some(2));
        assert_eq!(paid.minutes(1201), Some(3));
        assert_eq!(paid.minutes(-1), None);
        assert_eq!(Paid { seconds: 600, gained: 0 }.minutes(10), None);
    }

    #[test]
    fn newer_play_counts_more_than_old_play() {
        let mut paid = Paid::default();
        paid.add(KEEP_SECS, KEEP_SECS);
        for _ in 0..8 {
            paid.add(KEEP_SECS / 2, KEEP_SECS * 5);
        }
        assert!(paid.seconds <= KEEP_SECS);
        assert!(paid.gained > paid.seconds * 9, "{paid:?}");
    }

    #[test]
    fn times_are_kept_per_character_and_change_the_plan() {
        let who = "times keeper";
        let mut book = TimeBook::of_login(who).unwrap();
        book.add(Counted::Gold, 5000, secs(300)).unwrap();
        book.add(Counted::Reputation(7), 900, secs(180)).unwrap();
        book.add(Counted::Reputation(8), 0, secs(900)).unwrap();

        let mut goals = Goals::default();
        goals.add(GoalKind::Gold { amount: 11_000 }).unwrap();
        let mut scan = Scan::nothing("not read");
        scan.gold = Reading::Known(1000);
        scan.reputation_points.insert(7, 900);
        let planned = |login: &str| {
            let mut plan = plan(&scan, &goals, &CsvFacts::default());
            TimeBook::of_login(login).unwrap().fill(&mut plan, &scan);
            plan.steps.remove(0)
        };
        let step = planned(who);
        assert_eq!(step.time.takes, Some(10));
        assert!(!step.not_known.contains(&"the time it takes"));
        let step = planned("someone else");
        assert_eq!(step.time.takes, None);
        assert!(step.not_known.contains(&"the time it takes"));

        let book = TimeBook::of_login(who).unwrap();
        let rank = |id, rank| book.minutes(&Target::Reputation { id, rank }, &scan);
        assert_eq!(rank(7, 3), Some(9));
        assert_eq!(rank(8, 3), None);
    }

    #[test]
    fn a_damaged_file_starts_again_and_a_newer_one_is_left_alone() {
        let who = "times damaged";
        let path = TimeBook::of_login(who).unwrap().path;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();
        let mut book = TimeBook::of_login(who).unwrap();
        book.add(Counted::Gold, 10, secs(200)).unwrap();
        assert_eq!(TimeBook::of_login(who).unwrap().gold, Paid { seconds: 200, gained: 10 });

        let newer = r#"{"format":"beastquest-aio-times","version":2,"gold":{"other":1}}"#;
        std::fs::write(&path, newer).unwrap();
        let mut book = TimeBook::of_login(who).unwrap();
        book.add(Counted::Gold, 10, secs(200)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn a_read_error_is_not_a_silent_save_and_the_kept_book_opens_again() {
        let dir = std::env::temp_dir().join(format!("bq-unread-{}", std::process::id()));
        let key = AccountKey::try_from("fedcba9876543210".repeat(4)).unwrap();
        let path = TimeBook::open(&dir, &key).path;
        // A folder where the file should be cannot be read, and is neither missing nor damaged.
        std::fs::create_dir_all(&path).unwrap();
        let broken = TimeBook::open(&dir, &key);
        assert!(broken.unread.is_some());
        let why = broken.save().unwrap_err();
        assert!(why.contains("could not be read"), "{why}");
        let (kept, mut opened) = (Kept::default(), 0);
        let mut save = |kept: &Kept| {
            let open = || {
                opened += 1;
                Ok(TimeBook::open(&dir, &key))
            };
            kept.with("hero", open, |b| b.add(Counted::Gold, 500, secs(300))).unwrap()
        };
        assert!(save(&kept).is_err());
        std::fs::remove_dir(&path).unwrap();
        assert_eq!(save(&kept), Ok(()));
        assert_eq!(save(&kept), Ok(()));
        assert_eq!(opened, 2, "opened again once the read error was gone, then kept");
        assert_eq!(TimeBook::open(&dir, &key).gold, Paid { seconds: 600, gained: 1000 });
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_goal_found_too_strong_goes_last_with_its_leveling_before_it() {
        let step = |title: &str, target, state| Step {
            sources: Vec::new(),
            target,
            title: title.into(),
            wanted: true,
            state,
            why: Vec::new(),
            time: Default::default(),
            not_known: Vec::new(),
        };
        let story = |title: &str, slot| step(title, Target::Story { slot, step: 1 }, State::Ready);
        let gold = || step("Gold", Target::Gold { amount: 10 }, State::Ready);
        let mut book = TimeBook::of_login("times leveling").unwrap();
        book.memory.wait("Finish Stone Will", 17, 22, "too strong");
        book.memory.wait("Finish Ashfall", 17, 20, "too strong");
        let mut scan = Scan::nothing("not read");
        scan.level = Reading::Known(17);
        let titles = |steps: Vec<Step>, scan: &Scan| {
            let mut plan = Plan { steps, ..Plan::default() };
            book.add_leveling(&mut plan, scan);
            plan.steps.into_iter().map(|s| s.title).collect::<Vec<_>>()
        };
        let all = || vec![story("Finish Stone Will", 1), story("Finish Ashfall", 2), gold()];
        assert_eq!(
            titles(all(), &scan),
            [
                "Gold",
                "Reach level 20 first, for Ashfall",
                "Finish Ashfall",
                "Reach level 22 first, for Stone Will",
                "Finish Stone Will"
            ]
        );
        // A level goal that gets there anyway needs no second one.
        let mut with_level = all();
        with_level.push(step("Reach level 30", Target::Level { level: 30 }, State::Ready));
        assert_eq!(titles(with_level, &scan), ["Gold", "Reach level 30", "Finish Ashfall", "Finish Stone Will"]);
        // A paused goal is not leveled up for.
        let paused = step("Finish Stone Will", Target::Story { slot: 1, step: 1 }, State::Blocked(vec!["Paused".into()]));
        assert_eq!(titles(vec![paused, gold()], &scan), ["Finish Stone Will", "Gold"]);
        // At the level, or with the level not read, the plan stays as it is.
        scan.level = Reading::Known(22);
        assert_eq!(titles(all(), &scan), ["Finish Stone Will", "Finish Ashfall", "Gold"]);
        assert_eq!(titles(all(), &Scan::nothing("not read")), ["Finish Stone Will", "Finish Ashfall", "Gold"]);
    }

    #[test]
    fn a_broken_or_huge_memory_counts_as_none() {
        let who = "times memory";
        let path = TimeBook::of_login(who).unwrap().path;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for text in [
            r#"{"format":"beastquest-aio-times","version":1,"memory":{"monsters":7}}"#.to_string(),
            " ".repeat(usize::try_from(MAX_BYTES).unwrap() + 1),
        ] {
            std::fs::write(&path, text).unwrap();
            let book = TimeBook::of_login(who).unwrap();
            assert_eq!(book.memory.points_per_min(&QuestChain::new("x"), 5, Some(10)), None);
        }
    }
}

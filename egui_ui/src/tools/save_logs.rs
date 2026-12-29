//! Save All Logs (Report a problem): every tab's Script and Debug logs, and this session's log,
//! into one new folder named for the time (`YYYYMMDD-HHMM`), one file per tab named by its
//! title. Every line is cut the way `beastquest-cli logs` cuts it (`control::redact::redact`):
//! passwords, tokens, email and webhook addresses go. Character and account names stay, so the
//! player reads the files before sharing them; the window says so.

use grimlite_bot::control::log_export::{LogSnapshot, TabLog};
use grimlite_bot::control::redact::redact;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The folder the saved folders go in, beside the session logs.
pub const SAVED_DIR: &str = "Saved logs";
/// This session's log, copied once into every saved folder.
pub const SESSION_FILE: &str = "BeastQuest session.log";
/// The longest file name a tab title gives (before `.log` and any ` (n)`).
const MAX_NAME: usize = 60;

static SESSION_LOG: Mutex<Option<PathBuf>> = Mutex::new(None);

/// The app tells where this session's log is (`session_log::open_session`).
pub fn note_session_log(path: &Path) {
    *SESSION_LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.to_path_buf());
}

fn session_log() -> Option<PathBuf> {
    SESSION_LOG.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

type Flush = Box<dyn Fn() -> bool + Send>;
static SESSION_FLUSH: Mutex<Option<Flush>> = Mutex::new(None);

/// The app tells how to get every line logged so far into the session log (its writer runs on
/// a thread of its own); Save All Logs calls it before it copies the file. It answers false when
/// the writer did not finish in time.
pub fn note_session_flush(flush: impl Fn() -> bool + Send + 'static) {
    *SESSION_FLUSH.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(flush));
}

/// Whether the session log holds every line logged so far (true when nothing was noted to ask).
fn flush_session() -> bool {
    SESSION_FLUSH.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_none_or(|flush| flush())
}

/// The last line of a saved session log whose writer had not caught up.
pub const SESSION_UNFINISHED: &str =
    "(BeastQuest was still writing this log when it was saved: its last few lines may be missing.)";

/// What one save wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub folder: PathBuf,
    /// The files in it, tabs first, then the session log when there was one.
    pub files: Vec<String>,
}

/// Saves every open tab's logs now, beside the session logs (in the settings folder when the
/// session log is not known). With no tab listed (no tabs registered), `fallback` is saved as the
/// only tab.
pub fn save_now(fallback: &grimlite_bot::Bot) -> io::Result<Saved> {
    let mut snapshot = grimlite_bot::control::log_export::tab_logs();
    if snapshot.tabs.is_empty() {
        snapshot.tabs.push(TabLog {
            tab: 0,
            title: "Account #1".into(),
            script: fallback.logs.script_lines(),
            debug: fallback.logs.debug_lines(),
        });
    }
    let session = session_log();
    let complete = session.is_none() || flush_session();
    let root = match session.as_deref().and_then(Path::parent) {
        Some(logs) => logs.join(SAVED_DIR),
        None => grimlite_bot::privacy::data_dir().join(SAVED_DIR),
    };
    save_into(&root, &snapshot, session.as_deref(), complete)
}

/// Writes `snapshot` into a new folder under `root`: `stamp`, or `stamp-2` and on when that
/// folder is already there (two saves in one minute). Nothing already there is overwritten.
pub fn save_all(root: &Path, snapshot: &LogSnapshot, session: Option<&Path>) -> io::Result<Saved> {
    save_into(root, snapshot, session, true)
}

/// `save_all`; when `complete` is false the session log's copy ends with `SESSION_UNFINISHED`.
fn save_into(root: &Path, snapshot: &LogSnapshot, session: Option<&Path>, complete: bool) -> io::Result<Saved> {
    fs::create_dir_all(root)?;
    let folder = new_folder(root, &snapshot.stamp)?;
    let mut taken = HashSet::from([SESSION_FILE.to_lowercase()]);
    let mut files = Vec::new();
    for tab in &snapshot.tabs {
        let name = file_name(&tab.title, &mut taken);
        write_new(&folder.join(&name), &tab_text(tab, &snapshot.stamp))?;
        files.push(name);
    }
    if let Some(session) = session {
        match fs::read_to_string(session) {
            Ok(text) => {
                let mut copy = cut_lines(text.lines());
                if !complete {
                    copy.push_str(SESSION_UNFINISHED);
                    copy.push('\n');
                }
                write_new(&folder.join(SESSION_FILE), &copy)?;
                files.push(SESSION_FILE.into());
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Saved { folder, files })
}

fn new_folder(root: &Path, stamp: &str) -> io::Result<PathBuf> {
    let stamp = if stamp.is_empty() { "logs" } else { stamp };
    for n in 1.. {
        let folder = if n == 1 { root.join(stamp) } else { root.join(format!("{stamp}-{n}")) };
        match fs::create_dir(&folder) {
            Ok(()) => return Ok(folder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && n < 1000 => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("the loop returns")
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut file: File = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// One tab's file: a short header, then its Script and Debug logs, every line cut.
pub fn tab_text(tab: &TabLog, stamp: &str) -> String {
    let mut out = format!(
        "BeastQuest logs for {}, saved {stamp}.\n\
         Passwords, tokens and email addresses are cut. Character and account names are not:\n\
         read this before you share it.\n",
        redact(&tab.title)
    );
    for (name, lines) in [("Script log", &tab.script), ("Debug log", &tab.debug)] {
        out.push_str(&format!("\n== {name} ({} lines) ==\n", lines.len()));
        out.push_str(&cut_lines(lines.iter().map(String::as_str)));
    }
    out
}

fn cut_lines<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines {
        out.push_str(&redact(line));
        out.push('\n');
    }
    out
}

/// A file name for a tab titled `title` that is safe on macOS, Windows and Linux and not yet in
/// `taken` (lower case, as macOS and Windows compare names); adds it to `taken`.
pub fn file_name(title: &str, taken: &mut HashSet<String>) -> String {
    let mut base: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '#' | '(' | ')') { c } else { '_' })
        .take(MAX_NAME)
        .collect();
    // Windows drops trailing dots and spaces; a leading dot hides the file.
    base = base.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if base.is_empty() {
        base = "Tab".into();
    }
    if is_reserved_on_windows(&base) {
        base.insert(0, '_');
    }
    for n in 1.. {
        let name = if n == 1 { format!("{base}.log") } else { format!("{base} ({n}).log") };
        if taken.insert(name.to_lowercase()) {
            return name;
        }
    }
    unreachable!("the loop returns")
}

fn is_reserved_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("bq-save-logs-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tab(title: &str, script: &[&str], debug: &[&str]) -> TabLog {
        TabLog {
            tab: 0,
            title: title.into(),
            script: script.iter().map(|s| s.to_string()).collect(),
            debug: debug.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn snapshot(tabs: Vec<TabLog>) -> LogSnapshot {
        LogSnapshot { stamp: "20261229-0905".into(), tabs }
    }

    #[test]
    fn every_tab_gets_its_own_file_in_one_dated_folder() {
        let dir = TempDir::new("every");
        let session = dir.0.join("beastquest-20261229-150000.log");
        fs::write(&session, "started\nmap loaded\n").unwrap();
        let tabs = vec![
            tab("Hero", &["[Bot] Loaded `Farm`"], &["Game loaded"]),
            tab("Account #2", &[], &["Waiting to log in"]),
            tab("hero", &["second Hero tab"], &[]),
        ];
        let saved = save_all(&dir.0.join(SAVED_DIR), &snapshot(tabs), Some(&session)).unwrap();
        assert_eq!(saved.folder, dir.0.join(SAVED_DIR).join("20261229-0905"));
        assert_eq!(saved.files, ["Hero.log", "Account #2.log", "hero (2).log", SESSION_FILE]);
        let mut on_disk: Vec<_> = fs::read_dir(&saved.folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        on_disk.sort();
        let mut expected = saved.files.clone();
        expected.sort();
        assert_eq!(on_disk, expected, "one file per tab, plus the session log");
        let hero = fs::read_to_string(saved.folder.join("Hero.log")).unwrap();
        assert!(hero.contains("Loaded `Farm`") && hero.contains("Game loaded"));
        assert!(fs::read_to_string(saved.folder.join("hero (2).log")).unwrap().contains("second Hero tab"));
        assert!(fs::read_to_string(saved.folder.join(SESSION_FILE)).unwrap().contains("map loaded"));

        // A second save in the same minute gets its own folder; the first is left as it was.
        let again = save_all(&dir.0.join(SAVED_DIR), &snapshot(vec![tab("Hero", &["later"], &[])]), None).unwrap();
        assert_eq!(again.folder, dir.0.join(SAVED_DIR).join("20261229-0905-2"));
        assert_eq!(fs::read_to_string(saved.folder.join("Hero.log")).unwrap(), hero);
    }

    #[test]
    fn a_password_or_token_is_written_cut_and_names_stay() {
        let dir = TempDir::new("cut");
        let secret_lines = [
            r#"{"strUsername":"HeroAcct","strPassword":"hunter2secret","strToken":"tok-9f8e7d"}"#,
            "<msg><login z='zone'><nick><![CDATA[HeroAcct]]></nick><pword><![CDATA[hunter2secret]]></pword></login></msg>",
            "mail me at hero.player@example.com",
        ];
        let session = dir.0.join("session.log");
        fs::write(&session, format!("{}\n", secret_lines[0])).unwrap();
        let tabs = vec![tab("Hero", &secret_lines, &secret_lines)];
        let saved = save_all(&dir.0, &snapshot(tabs), Some(&session)).unwrap();
        for name in &saved.files {
            let text = fs::read_to_string(saved.folder.join(name)).unwrap();
            for secret in ["hunter2secret", "tok-9f8e7d", "hero.player@example.com"] {
                assert!(!text.contains(secret), "{name} keeps {secret}:\n{text}");
            }
        }
        let hero = fs::read_to_string(saved.folder.join("Hero.log")).unwrap();
        assert!(hero.contains("BeastQuest logs for Hero"), "the character name stays:\n{hero}");
        // Cut exactly as `beastquest-cli logs` cuts (`logs.tail` sends `redact::redact(line)`).
        for line in secret_lines {
            assert!(hero.contains(&format!("{}\n", redact(line))), "{line}");
        }
    }

    #[test]
    fn file_names_are_safe_and_unique() {
        let mut taken = HashSet::from([SESSION_FILE.to_lowercase()]);
        let names: Vec<_> = [
            "Hero",
            "HERO",
            "a/b\\c:d*e?f\"g<h>i|j",
            "../../etc/passwd",
            "  .hidden.  ",
            "",
            "CON",
            "com1",
            "BeastQuest session",
            "Account #2",
            &"x".repeat(200),
        ]
        .iter()
        .map(|title| file_name(title, &mut taken))
        .collect();
        assert_eq!(names[..6], ["Hero.log", "HERO (2).log", "a_b_c_d_e_f_g_h_i_j.log", "_.._etc_passwd.log", "hidden.log", "Tab.log"]);
        assert_eq!(names[6..10], ["_CON.log", "_com1.log", "BeastQuest session (2).log", "Account #2.log"]);
        assert_eq!(names[10], format!("{}.log", "x".repeat(MAX_NAME)));
        let mut lower: Vec<_> = names.iter().map(|n| n.to_lowercase()).collect();
        lower.sort();
        lower.dedup();
        assert_eq!(lower.len(), names.len(), "unique even where case does not count");
        for name in &names {
            assert!(!name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']), "{name}");
            assert!(!name.starts_with('.') && name.ends_with(".log"), "{name}");
        }
    }

    #[test]
    fn save_now_gets_the_session_log_written_out_before_copying_it() {
        let dir = TempDir::new("flush");
        let session = dir.0.join("beastquest-20261229-150000.log");
        fs::write(&session, "started\n").unwrap();
        note_session_log(&session);
        let file = session.clone();
        // The writer's thread still holds the last line until it is asked to write it out.
        note_session_flush(move || {
            let mut log = OpenOptions::new().append(true).open(&file).unwrap();
            log.write_all(b"last line before saving\n").unwrap();
            true
        });
        let saved = save_now(&grimlite_bot::Bot::new());
        // A writer that did not catch up in time: the copy says its end may be missing.
        note_session_flush(|| false);
        let late = save_now(&grimlite_bot::Bot::new());
        *SESSION_LOG.lock().unwrap() = None;
        *SESSION_FLUSH.lock().unwrap() = None;
        let copied = fs::read_to_string(saved.unwrap().folder.join(SESSION_FILE)).unwrap();
        assert!(copied.contains("last line before saving"), "{copied}");
        assert!(!copied.contains(SESSION_UNFINISHED), "{copied}");
        let copied = fs::read_to_string(late.unwrap().folder.join(SESSION_FILE)).unwrap();
        assert!(copied.trim_end().ends_with(SESSION_UNFINISHED), "{copied}");
    }
}

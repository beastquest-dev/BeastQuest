//! BeastQuest's log files, in the logs folder (`folders::logs_dir`, `~/Library/Logs/BeastQuest`
//! on macOS):
//!
//! - one log per session (`beastquest-YYYYMMDD-HHMMSS.log`, UTC); the last `MAX_SESSIONS`
//!   are kept, all of them together within `MAX_TOTAL_BYTES`;
//! - one crash file per crash (`crash-YYYYMMDD-HHMMSS.txt`), written at once by the panic hook
//!   (the session log is written on another thread and may not get the last lines out), kept
//!   `CRASH_KEEP_DAYS` days.
//!
//! Every line written to either passes through `redact_line` first. Save All Logs (Report a
//! problem) copies the session log into a folder of its own under `Saved logs` here, which
//! `tidy` leaves alone.

use chrono::{DateTime, NaiveDateTime, Utc};
use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Session logs kept, this session's included.
pub const MAX_SESSIONS: usize = 5;
/// The most the session logs take together.
pub const MAX_TOTAL_BYTES: u64 = 25 * 1024 * 1024;
/// Each session log rotates here, keeping the session and older logs within `MAX_TOTAL_BYTES`.
pub const SESSION_CAP_BYTES: u64 = 10 * 1024 * 1024;
/// Crash files older than this are removed when BeastQuest starts.
pub const CRASH_KEEP_DAYS: i64 = 14;

const SESSION_PREFIX: &str = "beastquest-";
const SESSION_SUFFIX: &str = ".log";
const CRASH_PREFIX: &str = "crash-";
const CRASH_SUFFIX: &str = ".txt";

/// The one call point for secret redaction at BeastQuest's file sinks (the session log and crash
/// files): every line goes through here before it reaches a file. A failed proxy check names this
/// Mac's home addresses on screen; a file must not keep them.
pub fn redact_line(line: &str) -> Cow<'_, str> {
    // Verbose logging shows the game's trace, and the login answer carries the account.
    if ["sToken", "strEmail", "strPassword"].iter().any(|key| line.contains(key)) {
        return "[login response removed]\n".into();
    }
    grimlite_bot::privacy::scrub_addresses(line)
}

fn stamp(now: DateTime<Utc>) -> String {
    now.format("%Y%m%d-%H%M%S").to_string()
}

/// The time in one of BeastQuest's log file names (`prefix` stamp, maybe `-n`, `suffix`).
fn stamp_of(name: &str, prefix: &str, suffix: &str) -> Option<NaiveDateTime> {
    let middle = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    let stamp = middle.get(..15)?;
    let rest = &middle[15..];
    if !(rest.is_empty() || rest.strip_prefix('-').is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))) {
        return None;
    }
    NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S").ok()
}

/// Removes old session logs (beyond `MAX_SESSIONS - 1` older ones, or beyond what leaves room
/// for a new session within `MAX_TOTAL_BYTES`) and crash files older than `CRASH_KEEP_DAYS`.
/// Only BeastQuest's own file names are touched; anything else in the folder stays.
pub fn tidy(dir: &Path, now: DateTime<Utc>) -> io::Result<()> {
    let mut sessions = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        if let Some(when) = stamp_of(&name, SESSION_PREFIX, SESSION_SUFFIX) {
            sessions.push((when, name, meta.len()));
        } else if let Some(when) = stamp_of(&name, CRASH_PREFIX, CRASH_SUFFIX)
            && now.naive_utc().signed_duration_since(when) > chrono::Duration::days(CRASH_KEEP_DAYS)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
    // Newest first (a later "-n" of the same second sorts after its first).
    sessions.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.len().cmp(&a.1.len())).then(b.1.cmp(&a.1)));
    let room = MAX_TOTAL_BYTES - SESSION_CAP_BYTES;
    let mut kept = 0;
    let mut total = 0;
    for (_, name, len) in sessions {
        if kept < MAX_SESSIONS - 1 && total + len <= room {
            kept += 1;
            total += len;
        } else {
            let _ = fs::remove_file(dir.join(name));
        }
    }
    Ok(())
}

/// A new file `prefix` + stamp (+ `-n` if that name is taken) + `suffix` in `dir`, never one
/// that is already there.
fn create_new_named(dir: &Path, prefix: &str, now: DateTime<Utc>, suffix: &str) -> io::Result<(PathBuf, File)> {
    let stamp = stamp(now);
    for n in 1..100 {
        let name = if n == 1 {
            format!("{prefix}{stamp}{suffix}")
        } else {
            format!("{prefix}{stamp}-{n}{suffix}")
        };
        let path = dir.join(name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(io::Error::other("no free log file name"))
}

fn create_logs_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir)
}

/// Starts this session's log in `dir`: tidies the folder, then opens a new file.
pub fn open_session(dir: &Path, now: DateTime<Utc>) -> io::Result<(PathBuf, SessionWriter<File>)> {
    create_logs_dir(dir)?;
    if let Err(err) = tidy(dir, now) {
        // Logging is not up yet: say it on the console.
        eprintln!("Couldn't tidy the logs folder: {err}");
    }
    let (path, file) = create_new_named(dir, SESSION_PREFIX, now, SESSION_SUFFIX)?;
    grimlite_egui::tools::report::save_logs::note_session_log(&path);
    let rotate_dir = dir.to_path_buf();
    let writer = SessionWriter::new(file, redact_line, SESSION_CAP_BYTES).with_rotator(move || {
        let now = Utc::now();
        let (path, file) = create_new_named(&rotate_dir, SESSION_PREFIX, now, SESSION_SUFFIX)?;
        if let Err(err) = tidy(&rotate_dir, now) {
            eprintln!("Couldn't tidy the logs folder: {err}");
        }
        grimlite_egui::tools::report::save_logs::note_session_log(&path);
        Ok(file)
    });
    Ok((path, writer))
}

/// What ends a line cut to fit one file.
const TRUNCATED: &str = "... (line truncated)\n";

/// Cuts `line` (which ends in `\n`) to at most `cap` bytes, on a character boundary, so one line
/// alone never goes past a file's cap.
fn fit_line(line: &mut String, cap: u64) {
    let cap = usize::try_from(cap).unwrap_or(usize::MAX);
    if line.len() <= cap {
        return;
    }
    let (suffix, room) = if cap > TRUNCATED.len() { (TRUNCATED, cap - TRUNCATED.len()) } else { ("\n", cap.saturating_sub(1)) };
    let mut keep = room.min(line.len());
    while !line.is_char_boundary(keep) {
        keep -= 1;
    }
    line.truncate(keep);
    line.push_str(suffix);
}

/// The session log's writer: whole lines, each through the redaction, up to a cap.
pub struct SessionWriter<W: Write> {
    inner: W,
    redact: fn(&str) -> Cow<'_, str>,
    pending: Vec<u8>,
    written: u64,
    cap: u64,
    capped: bool,
    rotator: Option<Box<dyn FnMut() -> io::Result<W> + Send>>,
}

impl<W: Write> SessionWriter<W> {
    pub fn new(inner: W, redact: fn(&str) -> Cow<'_, str>, cap: u64) -> Self {
        Self {
            inner,
            redact,
            pending: Vec::new(),
            written: 0,
            cap,
            capped: false,
            rotator: None,
        }
    }

    fn with_rotator(mut self, rotator: impl FnMut() -> io::Result<W> + Send + 'static) -> Self {
        self.rotator = Some(Box::new(rotator));
        self
    }

    fn emit(&mut self, line: &[u8]) -> io::Result<()> {
        if self.capped {
            return Ok(());
        }
        let text = String::from_utf8_lossy(line);
        let mut out = (self.redact)(&text).into_owned();
        out.push('\n');
        fit_line(&mut out, self.cap);
        if self.written + out.len() as u64 > self.cap {
            // A file with nothing in it yet is never left behind for a new one (`fit_line` makes
            // every line fit an empty file).
            if self.written > 0
                && let Some(rotator) = self.rotator.as_mut()
            {
                match rotator() {
                    Ok(next) => {
                        let notice = format!(
                            "(This session's log reached {} MB; continuing in a new file.)\n",
                            self.cap / (1024 * 1024)
                        );
                        let mut old = std::mem::replace(&mut self.inner, next);
                        self.written = 0;
                        let _ = old.write_all(notice.as_bytes()).and_then(|()| old.flush());
                    }
                    Err(err) => {
                        // Not tried again: one notice, and the old file stops growing.
                        self.capped = true;
                        let notice = format!(
                            "(This session's log reached {} MB and no new file could be started ({err}); later lines are not kept.)\n",
                            self.cap / (1024 * 1024)
                        );
                        return self.inner.write_all(notice.as_bytes());
                    }
                }
            } else {
                self.capped = true;
                let notice = format!("(This session's log reached {} MB; later lines are not kept.)\n", self.cap / (1024 * 1024));
                return self.inner.write_all(notice.as_bytes());
            }
        }
        self.written += out.len() as u64;
        self.inner.write_all(out.as_bytes())
    }
}

impl<W: Write> Write for SessionWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(buf);
        while let Some(at) = self.pending.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=at).take(at).collect();
            self.emit(&line)?;
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.pending.is_empty() {
            let line = std::mem::take(&mut self.pending);
            self.emit(&line)?;
        }
        self.inner.flush()
    }
}

impl<W: Write> Drop for SessionWriter<W> {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// The longest Save All Logs waits for the session log's writer. It waits on the window's
/// thread, so the window stays frozen that long at most.
pub const SAVE_FLUSH_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

/// Lines waiting for the log's own thread; past this, new lines are dropped so the game never
/// waits on the disk (what `tracing_appender::non_blocking` did before).
const PIPE_LINES: usize = 128_000;

enum PipeMsg {
    Line(Vec<u8>),
    /// Everything sent before it is in the file once the answer comes.
    Flush(std::sync::mpsc::Sender<()>),
    Stop,
}

/// The session log's writer for `tracing`: each line goes to the log's own thread. Unlike
/// `tracing_appender::non_blocking`, `PipeFlush::flush` waits until every earlier line is in
/// the file, so Save All Logs copies the whole log.
#[derive(Clone)]
pub struct PipeWriter(std::sync::mpsc::SyncSender<PipeMsg>);

impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Full or closed: the line is dropped, never waited for.
        let _ = self.0.try_send(PipeMsg::Line(buf.to_vec()));
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Asks the log's thread to write out everything sent so far.
#[derive(Clone)]
pub struct PipeFlush(std::sync::mpsc::SyncSender<PipeMsg>);

impl PipeFlush {
    /// Waits, at most `timeout`, until every line sent before this call is in the file. False
    /// when the time ran out or the log's thread has ended.
    pub fn flush(&self, timeout: std::time::Duration) -> bool {
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let deadline = std::time::Instant::now() + timeout;
        send_by(&self.0, PipeMsg::Flush(done), deadline)
            && wait.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).is_ok()
    }
}

/// Ends the log's thread when dropped, after it writes out what it holds (waiting at most a
/// second, as `tracing_appender`'s guard did).
pub struct PipeGuard {
    tx: std::sync::mpsc::SyncSender<PipeMsg>,
    done: std::sync::mpsc::Receiver<()>,
}

impl Drop for PipeGuard {
    fn drop(&mut self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        if send_by(&self.tx, PipeMsg::Stop, deadline) {
            let _ = self.done.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()));
        }
    }
}

/// Sends `msg` when the queue has room by `deadline`; false when it had none or the thread ended.
fn send_by(tx: &std::sync::mpsc::SyncSender<PipeMsg>, mut msg: PipeMsg, deadline: std::time::Instant) -> bool {
    loop {
        match tx.try_send(msg) {
            Ok(()) => return true,
            Err(std::sync::mpsc::TrySendError::Full(back)) if std::time::Instant::now() < deadline => {
                msg = back;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(_) => return false,
        }
    }
}

/// Starts the log's thread over `writer`.
pub fn pipe<W: Write + Send + 'static>(mut writer: W) -> (PipeWriter, PipeFlush, PipeGuard) {
    let (tx, rx) = std::sync::mpsc::sync_channel(PIPE_LINES);
    let (finished, done) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("session log".into()).spawn(move || {
        for msg in rx {
            match msg {
                PipeMsg::Line(line) => {
                    let _ = writer.write_all(&line);
                }
                PipeMsg::Flush(answer) => {
                    let _ = writer.flush();
                    let _ = answer.send(());
                }
                PipeMsg::Stop => break,
            }
        }
        let _ = writer.flush();
        drop(writer);
        let _ = finished.send(());
    });
    if let Err(err) = spawned {
        eprintln!("Couldn't start the session log's thread: {err}");
    }
    (PipeWriter(tx.clone()), PipeFlush(tx.clone()), PipeGuard { tx, done })
}

/// What a crash file says: the error, where it happened, the game script's stack if there was
/// one, and the program's own stack.
pub fn crash_report(
    message: &str,
    location: Option<String>,
    thread: &str,
    script_stack: Option<&str>,
    backtrace: &str,
) -> String {
    let mut text = format!(
        "BeastQuest {} crashed.\nError: {message}\nWhere: {}\nThread: {thread}\nSystem: {} {}\n",
        env!("CARGO_PKG_VERSION"),
        location.unwrap_or_else(|| "unknown".into()),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    if let Some(stack) = script_stack {
        text.push_str("\nGame script stack:\n");
        text.push_str(stack);
        text.push('\n');
    }
    text.push_str("\nProgram stack:\n");
    text.push_str(backtrace);
    text.push('\n');
    text
}

/// Writes `report` as a new crash file in `dir`, each line through the redaction, and makes
/// sure it is on disk before returning (the process ends right after a crash).
pub fn write_crash_file(dir: &Path, now: DateTime<Utc>, report: &str) -> io::Result<PathBuf> {
    create_logs_dir(dir)?;
    let (path, mut file) = create_new_named(dir, CRASH_PREFIX, now, CRASH_SUFFIX)?;
    for line in report.lines() {
        file.write_all(redact_line(line).as_bytes())?;
        file.write_all(b"\n")?;
    }
    file.sync_all()?;
    Ok(path)
}

/// The crash file for a panic: everything `crash_report` names, from the hook's `info`.
pub fn record_panic(dir: &Path, now: DateTime<Utc>, info: &std::panic::PanicHookInfo, script_stack: Option<&str>) -> io::Result<PathBuf> {
    let message = info.payload_as_str().unwrap_or("panic occurred");
    let location = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
    let thread = std::thread::current();
    let report = crash_report(
        message,
        location,
        thread.name().unwrap_or("unnamed"),
        script_stack,
        &std::backtrace::Backtrace::force_capture().to_string(),
    );
    write_crash_file(dir, now, &report)
}

/// What the crash dialog says: Mac words, where the details are, nothing about another system.
pub fn crash_dialog_text(message: &str, graphics_reset: bool, crash_file: Option<&Path>, logs_dir: &Path) -> String {
    let saved = match crash_file {
        Some(path) => format!(
            "Details were saved to {}. The logs of the last {MAX_SESSIONS} sessions are in the same folder.",
            crate::folders::shown(path)
        ),
        None => format!(
            "The details could not be saved. This session's log in {} has what was written before the error.",
            crate::folders::shown(logs_dir)
        ),
    };
    if graphics_reset {
        format!(
            "The graphics system stopped responding or was reset (for example after a system \
            update, or because the Mac ran out of graphics memory), so BeastQuest has to \
            close.\n\nPlease start BeastQuest again. If this keeps happening in crowded rooms, \
            set Quality to LOW in AQW's options.\n\n{saved}"
        )
    } else {
        format!(
            "BeastQuest ran into an error and has to close.\n\n{}\n\n{saved}",
            redact_line(message)
        )
    }
}

/// The newest crash file in `dir`, if there is one.
fn newest_crash(dir: &Path) -> Option<String> {
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter_map(|name| Some((stamp_of(&name, CRASH_PREFIX, CRASH_SUFFIX)?, name)))
        .max()
        .map(|(_, name)| name)
}

/// Help > Report a bug: BeastQuest's own report, made and kept on this Mac. It says where the
/// logs and crash files are and what to write; nothing is sent and no web page is opened.
/// (EVIDENCE's report bundle takes over this entry when it lands.)
pub fn local_report(logs_dir: &Path, ruffle_version: &str) -> String {
    let crash = match newest_crash(logs_dir) {
        Some(name) => format!("Newest crash file: {name}"),
        None => format!("No crash file from the last {CRASH_KEEP_DAYS} days."),
    };
    format!(
        "BeastQuest {} (Ruffle {ruffle_version}) on {} {}\n\n\
        Logs of the last {MAX_SESSIONS} sessions and crash files: {}\n{crash}\n\n\
        Write down what you did, what you expected and what happened. Nothing is sent from \
        this Mac: share what you choose yourself. Read a log before you share it, as it can \
        name your character.",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::folders::shown(logs_dir),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn the_bug_report_is_local_and_points_at_the_logs() {
        let dir = TempDir::new("report");
        let report = local_report(&dir.0, "test");
        assert!(report.contains("No crash file"), "{report}");
        assert!(!report.contains("http") && !report.contains("discord") && !report.contains('\u{2014}'));
        write_crash_file(&dir.0, at(3, 9), "Error: x").unwrap();
        write_crash_file(&dir.0, at(5, 9), "Error: y").unwrap();
        let report = local_report(&dir.0, "test");
        assert!(report.contains("Newest crash file: crash-20261205-090000.txt"), "{report}");
        assert!(report.contains(&crate::folders::shown(&dir.0)), "{report}");
    }
    use std::cell::RefCell;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "bq-logs-{name}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn at(day: u32, hour: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap()
    }

    fn names(dir: &Path, prefix: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .filter(|n| n.starts_with(prefix))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn sessions_survive_a_relaunch_and_only_the_last_five_are_kept() {
        let dir = TempDir::new("sessions");
        fs::write(dir.0.join("notes.txt"), b"not ours").unwrap();
        for day in 1..=7 {
            let (path, mut writer) = open_session(&dir.0, at(day, 9)).unwrap();
            writeln!(writer, "session {day} started").unwrap();
            drop(writer);
            assert!(fs::read_to_string(&path).unwrap().contains(&format!("session {day} started")));
        }
        let kept = names(&dir.0, SESSION_PREFIX);
        assert_eq!(kept.len(), MAX_SESSIONS, "{kept:?}");
        assert_eq!(kept[0], "beastquest-20261203-090000.log");
        assert_eq!(kept[4], "beastquest-20261207-090000.log");
        assert!(dir.0.join("notes.txt").is_file());

        // Two starts in the same second get two files.
        let (a, _) = open_session(&dir.0, at(8, 9)).unwrap();
        let (b, _) = open_session(&dir.0, at(8, 9)).unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn saved_logs_folders_are_left_alone_and_get_this_session() {
        use grimlite_egui::tools::report::save_logs;
        let dir = TempDir::new("saved");
        let kept = dir.0.join(save_logs::SAVED_DIR).join("20261201-0900");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("Hero.log"), "old save\n").unwrap();
        for day in 1..=9 {
            let (_, mut writer) = open_session(&dir.0, at(day, 9)).unwrap();
            writeln!(writer, "session {day}").unwrap();
        }
        assert_eq!(fs::read_to_string(kept.join("Hero.log")).unwrap(), "old save\n");
        assert_eq!(names(&dir.0, SESSION_PREFIX).len(), MAX_SESSIONS);

        // A save goes beside the session logs and takes this session's log, cut. (`save_now`
        // reads the path `open_session` noted, which the other tests here change as they run.)
        let (path, mut writer) = open_session(&dir.0, at(10, 9)).unwrap();
        writeln!(writer, "map loaded").unwrap();
        drop(writer);
        let snapshot = grimlite_bot::control::log_export::LogSnapshot { stamp: "20261210-0900".into(), tabs: vec![] };
        let root = path.parent().unwrap().join(save_logs::SAVED_DIR);
        let saved = save_logs::save_all(&root, &snapshot, Some(&path)).unwrap();
        assert!(saved.folder.starts_with(dir.0.join(save_logs::SAVED_DIR)), "{}", saved.folder.display());
        assert!(saved.files.iter().any(|f| f == save_logs::SESSION_FILE));
        assert!(fs::read_to_string(saved.folder.join(save_logs::SESSION_FILE)).unwrap().contains("map loaded"));
    }

    #[test]
    fn old_sessions_give_way_to_keep_the_total_under_the_cap() {
        let dir = TempDir::new("total");
        let big = vec![b'x'; 6 * 1024 * 1024];
        for day in 1..=3 {
            fs::write(dir.0.join(format!("beastquest-202612{day:02}-090000.log")), &big).unwrap();
        }
        tidy(&dir.0, at(4, 9)).unwrap();
        let kept = names(&dir.0, SESSION_PREFIX);
        // Room for older sessions: 25 MB less this session's 10 MB, so two of 6 MB.
        assert_eq!(kept, ["beastquest-20261202-090000.log", "beastquest-20261203-090000.log"]);
        let total: u64 = kept.iter().map(|n| fs::metadata(dir.0.join(n)).unwrap().len()).sum();
        assert!(total + SESSION_CAP_BYTES <= MAX_TOTAL_BYTES);
    }

    #[test]
    fn a_session_log_stops_at_its_cap_with_one_line_saying_so() {
        let mut out = Vec::new();
        {
            let mut writer = SessionWriter::new(&mut out, redact_line, 100);
            for i in 0..50 {
                writeln!(writer, "line {i}").unwrap();
            }
        }
        let text = String::from_utf8(out).unwrap();
        assert!(text.len() < 300, "{text}");
        assert!(text.starts_with("line 0\n"));
        assert_eq!(text.matches("later lines are not kept").count(), 1);
        assert!(!text.contains("line 49"));
    }

    #[test]
    fn a_real_session_rotates_and_keeps_lines_written_after_the_cap() {
        let dir = TempDir::new("rotate");
        let (first, mut writer) = open_session(&dir.0, at(1, 9)).unwrap();
        let pending = "after the cap";
        let under = "x".repeat(9 * 1024 * 1024);
        writeln!(writer, "{under}").unwrap();
        let over = "y".repeat(2 * 1024 * 1024);
        writeln!(writer, "{over}").unwrap();
        writeln!(writer, "{pending}").unwrap();
        drop(writer);

        let files = names(&dir.0, SESSION_PREFIX);
        assert_eq!(files.len(), 2, "{files:?}");
        let rotated = files.iter().map(|name| dir.0.join(name)).find(|path| path != &first).unwrap();
        let current = fs::read_to_string(rotated).unwrap();
        assert!(fs::read_to_string(&first).unwrap().ends_with("continuing in a new file.)\n"));
        assert!(!current.contains("continuing in a new file"));
        assert!(current.contains(pending));
        let total: u64 = files.iter().map(|name| fs::metadata(dir.0.join(name)).unwrap().len()).sum();
        assert!(total <= MAX_TOTAL_BYTES, "{total} > {MAX_TOTAL_BYTES}");
    }

    /// An in-memory file the test can read while the writer holds it.
    #[derive(Clone, Default)]
    struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Shared {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_failed_rotation_is_not_retried_and_the_old_file_stops_growing() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let first = Shared::default();
        let tries = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = tries.clone();
        let mut writer = SessionWriter::new(first.clone(), redact_line, 100).with_rotator(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            Err(io::Error::other("disk full"))
        });
        for i in 0..50 {
            writeln!(writer, "line {i}").unwrap();
        }
        assert!(writer.capped);
        assert_eq!(tries.load(Ordering::SeqCst), 1);
        let size = first.text().len();
        for i in 50..100 {
            writeln!(writer, "line {i}").unwrap();
        }
        drop(writer);
        let text = first.text();
        assert_eq!(text.len(), size, "{text}");
        assert_eq!(text.matches("later lines are not kept").count(), 1, "{text}");
        assert!(text.contains("disk full") && !text.contains("line 49"), "{text}");
        assert_eq!(tries.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_oversized_line_is_cut_to_the_cap_and_no_empty_file_is_left() {
        let files = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Shared>::new()));
        let first = Shared::default();
        let made = files.clone();
        let cap = 100;
        let mut writer = SessionWriter::new(first.clone(), redact_line, cap).with_rotator(move || {
            let next = Shared::default();
            made.lock().unwrap().push(next.clone());
            Ok(next)
        });
        // Two-byte characters, so a cut at a byte count can land inside one.
        let long = "\u{e9}".repeat(500);
        writeln!(writer, "{long}").unwrap();
        assert!(files.lock().unwrap().is_empty(), "an empty file was rotated away");
        let cut = first.text();
        assert!(cut.len() as u64 <= cap, "{} bytes", cut.len());
        assert!(cut.starts_with('\u{e9}') && cut.ends_with("... (line truncated)\n"), "{cut}");

        // The next line goes to a new file, which starts with it.
        writeln!(writer, "after").unwrap();
        drop(writer);
        let made = files.lock().unwrap();
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].text(), "after\n");
        assert!(first.text().starts_with(&cut) && first.text().ends_with("continuing in a new file.)\n"));

        // Tiny caps still give a line that fits.
        for cap in [1u64, 5, 21, 22] {
            let mut line = "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\n".to_string();
            fit_line(&mut line, cap);
            assert!(line.len() as u64 <= cap && line.ends_with('\n'), "{cap}: {line:?}");
        }
    }

    fn seeded_redaction(line: &str) -> Cow<'_, str> {
        if line.contains("seeded-token-3141") {
            Cow::Owned(line.replace("seeded-token-3141", "[removed]"))
        } else {
            Cow::Borrowed(line)
        }
    }

    /// Every line reaches the file through the redaction, also a line split over two writes
    /// and the last line without its newline. (EVIDENCE's redaction itself is not built yet:
    /// `redact_line` passes lines through, so this uses a stand-in.)
    #[test]
    fn every_line_goes_through_the_redaction_call_point() {
        let mut out = Vec::new();
        {
            let mut writer = SessionWriter::new(&mut out, seeded_redaction, SESSION_CAP_BYTES);
            writer.write_all(b"login with seeded-tok").unwrap();
            writer.write_all(b"en-3141 ok\nsecond seeded-token-3141\nlast seeded-token-3141").unwrap();
        }
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("seeded-token-3141"), "{text}");
        assert_eq!(text.matches("[removed]").count(), 3, "{text}");
        assert!(text.ends_with("last [removed]\n"));
        // The call point takes addresses out and leaves the rest.
        assert_eq!(redact_line("a b"), "a b");
        assert_eq!(
            redact_line("leak from 203.0.113.7 (2001:db8:1:2::/64), 198.51.100.4:8080."),
            "leak from [address] ([address]/64), [address]:8080."
        );
        let kept = "12:34:56 std::fs bad::adder 1.2.3 via 127.0.0.1:1080 and [::1]";
        assert_eq!(redact_line(kept), kept);
    }

    thread_local! {
        static CRASH_DIR: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// A real panic, through a panic hook that writes the crash file as BeastQuest's does
    /// (`record_panic`), and then a relaunch: the crash file is still there, readable, and goes
    /// only after `CRASH_KEEP_DAYS`. The hook only acts on this test's thread; every other panic
    /// goes to the hook that was there before.
    #[test]
    fn a_forced_panic_leaves_a_readable_crash_file_after_relaunch() {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        INSTALL.call_once(|| {
            let previous = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                match CRASH_DIR.with(|dir| dir.borrow().clone()) {
                    Some(dir) => {
                        // Quiet here: a failure shows as the missing file below.
                        let _ = record_panic(&dir, at(10, 9), info, Some("Game.onLoad"));
                    }
                    None => previous(info),
                }
            }));
        });
        let dir = TempDir::new("crash");
        let for_thread = dir.0.clone();
        let result = std::thread::Builder::new()
            .name("crash-test".into())
            .spawn(move || {
                CRASH_DIR.with(|d| *d.borrow_mut() = Some(for_thread));
                panic!("seeded crash 4242");
            })
            .unwrap()
            .join();
        assert!(result.is_err());

        // The next start: a new session, and the folder tidied a day later.
        let (_, writer) = open_session(&dir.0, at(11, 9)).unwrap();
        drop(writer);
        let crashes = names(&dir.0, CRASH_PREFIX);
        assert_eq!(crashes, ["crash-20261210-090000.txt"]);
        let text = fs::read_to_string(dir.0.join(&crashes[0])).unwrap();
        assert!(text.contains("Error: seeded crash 4242"), "{text}");
        assert!(text.contains("session_log.rs"), "{text}");
        assert!(text.contains("Thread: crash-test"), "{text}");
        assert!(text.contains("Game.onLoad"), "{text}");

        tidy(&dir.0, at(24, 9)).unwrap();
        assert_eq!(names(&dir.0, CRASH_PREFIX).len(), 1, "at 14 days it stays");
        tidy(&dir.0, at(25, 10)).unwrap();
        assert!(names(&dir.0, CRASH_PREFIX).is_empty(), "after 14 days it goes");
    }

    #[test]
    fn the_crash_dialog_names_mac_places_only() {
        let logs = crate::folders::logs_dir();
        let file = logs.join("crash-20261210-090000.txt");
        for text in [
            crash_dialog_text("index out of bounds", false, Some(&file), &logs),
            crash_dialog_text("Device lost", true, Some(&file), &logs),
            crash_dialog_text("index out of bounds", false, None, &logs),
        ] {
            for word in ["Windows", "LOCALAPPDATA", "%", "ruffle", "\\"] {
                assert!(!text.contains(word), "{word} in {text}");
            }
            #[cfg(target_os = "macos")]
            assert!(text.contains("~/Library/Logs/BeastQuest"), "{text}");
        }
    }

    /// A writer that takes its time with each line, like a slow disk.
    struct Slow(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl Write for Slow {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            std::thread::sleep(std::time::Duration::from_millis(20));
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_flush_waits_until_every_earlier_line_is_written() {
        let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (mut writer, flush, guard) = pipe(Slow(out.clone()));
        for n in 1..=5 {
            writer.write_all(format!("line {n}\n").as_bytes()).unwrap();
        }
        assert!(flush.flush(std::time::Duration::from_secs(5)));
        let text = String::from_utf8(out.lock().unwrap().clone()).unwrap();
        assert_eq!(text, "line 1\nline 2\nline 3\nline 4\nline 5\n");
        drop(guard);
        writer.write_all(b"after the end\n").unwrap();
        assert!(!flush.flush(std::time::Duration::from_millis(200)), "the thread has ended");
    }

    /// A writer stuck on a slow disk holds Save All Logs (and the window) for `SAVE_FLUSH_WAIT`
    /// at most, and the answer says it did not finish.
    #[test]
    fn a_stuck_writer_holds_a_save_for_a_moment_only() {
        assert!(SAVE_FLUSH_WAIT <= std::time::Duration::from_millis(300), "{SAVE_FLUSH_WAIT:?}");
        struct Stuck;
        impl Write for Stuck {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                std::thread::sleep(std::time::Duration::from_secs(3));
                Ok(buf.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let (mut writer, flush, guard) = pipe(Stuck);
        writer.write_all(b"a line the disk is slow to take\n").unwrap();
        let asked = std::time::Instant::now();
        assert!(!flush.flush(SAVE_FLUSH_WAIT), "the writer had not finished");
        assert!(asked.elapsed() < std::time::Duration::from_millis(800), "{:?}", asked.elapsed());
        drop(guard);
    }
}

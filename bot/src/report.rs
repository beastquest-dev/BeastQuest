//! The text of a problem report ("Report a problem" in About and Help).
//!
//! The report is posted on a public page, so it is built from an allow-list. Facts are numbers,
//! switches and fixed words. A log line is never copied: it is matched against [`KNOWN_LINES`],
//! the app's own warnings, and the report shows our wording of that warning with everything that
//! varied (names, servers, paths, error text) replaced by `...`. Only the time and short plain
//! numbers marked `{n}` come from the line. A line that matches nothing is counted, not shown.
//!
//! A report always fits one Discord message ([`MAX_LEN`]). Whole lines are left out for that,
//! never part of one, and the report says how many.

use crate::options::{BotOptions, OptionField};
use std::fmt::Write as _;

/// How many log lines a report shows, newest last.
pub const MAX_LOG_LINES: usize = 30;

/// The longest report. A Discord message holds 2,000, which leaves 200 for the player's own words.
/// Counted in UTF-16 units, so never less than what Discord counts.
pub const MAX_LEN: usize = 1_800;

/// The app's own error and warning lines, as they stand in the source. `{n}` is a plain number,
/// shown as it was; `{}` is anything else, shown as `...`.
const KNOWN_LINES: &[&str] = &[
    "[Action {}] worker stopped: {}",
    "[Action {}] {}",
    "[AntiMod] Game Staff detected ({}) while botting",
    "[AutoRelogin] Failed to connect to `{}`",
    "[AutoRelogin] Re-authentication failed (missing credentials or login screen)",
    "[AutoRelogin] Timed out waiting for server list",
    "[Bot] LoadBot file not found: `{}` ({})",
    "[Bot] LoadBot parse error (`{}`): {}",
    "[Bot] LoadBot read error ({}): {}",
    "[Bot] LoadBot skipped empty bot `{}`",
    "[Bot] Not started: drop filter: {}",
    "[Bot] Return ignored (no parent bot on call stack)",
    "[Bot] Skipping unsupported command: {}",
    "[Bot] Slow step: {}",
    "[Bot] Stalled: {}",
    "[Bot] Stopped (logged out, auto-relogin disabled)",
    "[Bot] Stopped: {}",
    "[Bot] The run record was not saved ({}).",
    "[C# helper] compile cache not filled: {}",
    "[Drop filter] Could not pick up {}: {}",
    "[Drops] Saved drop filter not used: {}",
    "[Follower] Load failed: {}",
    "[Follower] Save failed: {}",
    "[Follower] The leader's party invitation had no party number; not accepted",
    "[Guard] {}",
    "[LagKiller] {}",
    "[Maid] Goto failed -> joining safe `{}`",
    "[Maid] Stopping: failed to goto `{}` {n}/{n} times",
    "[MultiLaunch] Timeout waiting for Game.swf to load",
    "[Packet Cmd] {}",
    "[Packet Spam] {}",
    "[Plugin:{}] refused more game calls; further refusals are not logged",
    "[Plugin:{}] refused {}: {}",
    "[Plugins] '{}' fell behind the packets: skipped {n} (its on_packet is slower than they come in)",
    "[Plugins] Auto-load failed for {}: {}",
    "[Quest] Failed to accept {n}: quest not loaded",
    "[Server Warning] {}",
    "[Spammer] {}",
];

/// Everything a report says besides the log. Nothing here can hold a name, a path or an address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub app_version: String,
    /// `CFBundleVersion` of the running app; `None` outside an app bundle. On Linux, which package
    /// it runs from.
    pub app_build: Option<String>,
    /// The system's version: macOS's, or the Linux distribution's name and version.
    pub macos_version: Option<String>,
    pub chip: Option<String>,
    pub memory_bytes: Option<u64>,
    pub app_memory_bytes: Option<u64>,
    pub open_tabs: Option<usize>,
    /// Game options by plain name, numbers and switches only (see [`game_options`]).
    pub game_options: Vec<(&'static str, String)>,
    /// Performance settings, in our own fixed words.
    pub performance: Vec<(&'static str, String)>,
    /// Whether C# scripts can run in this copy of the app.
    pub helper_ready: bool,
    pub helper_running: bool,
    /// `None` when this build has no AI Control.
    pub ai_control: Option<bool>,
}

impl Facts {
    /// What the core can read by itself: versions, chip, memory size.
    pub fn from_system() -> Self {
        Self {
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            app_build: bundle_build(),
            macos_version: system_version(),
            chip: chip(),
            memory_bytes: memory_bytes(),
            ..Self::default()
        }
    }
}

/// The game options a report lists. Built from the switches and numbers only: the followed
/// player's name and the wallpaper's path are not among [`OptionField`]s.
pub fn game_options(options: &BotOptions) -> Vec<(&'static str, String)> {
    OptionField::ALL
        .iter()
        .map(|&field| {
            let value = field.read(options);
            let shown = if field.is_number() { value.to_string() } else { on_off(value != 0).to_owned() };
            (option_label(field), shown)
        })
        .collect()
}

fn option_label(field: OptionField) -> &'static str {
    match field {
        OptionField::InfiniteRange => "Infinite range",
        OptionField::ProvokeMonsters => "Provoke monsters",
        OptionField::EnemyMagnet => "Enemy magnet",
        OptionField::LagKiller => "Lag killer",
        OptionField::HidePlayers => "Hide players",
        OptionField::DisableAnimations => "Disable animations",
        OptionField::SkipCutscenes => "Skip cutscenes",
        OptionField::WalkSpeedEnabled => "Custom walk speed",
        OptionField::WalkSpeed => "Walk speed",
        OptionField::AntiCounter => "Anti-counter",
        OptionField::Fps => "Frame rate",
    }
}

pub fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The whole report, at most [`MAX_LEN`] long. `log` is the debug log, oldest first.
pub fn build(facts: &Facts, log: &[String]) -> String {
    let safe: Vec<String> = log.iter().filter_map(|line| safe_line(line)).collect();
    let last = &safe[safe.len().saturating_sub(MAX_LOG_LINES)..];
    fit(facts, last, log.len() - safe.len())
}

fn fits(report: &str) -> bool {
    report.encode_utf16().count() <= MAX_LEN
}

/// The report with as many of `lines` (already safe to show, oldest first) as fit, the newest
/// first in line. Settings go only when the report is too long without any log line.
fn fit(facts: &Facts, lines: &[String], unknown: usize) -> String {
    let all: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut settings = facts.game_options.len() + facts.performance.len();
    let whole = write(facts, settings, &all, 0, unknown);
    if fits(&whole) {
        return whole;
    }
    while settings > 0 && !fits(&write(facts, settings, &[], all.len(), unknown)) {
        settings -= 1;
    }
    let with = |kept: &[&str]| write(facts, settings, kept, all.len() - kept.len(), unknown);
    let mut kept: Vec<&str> = Vec::new();
    for line in all.iter().rev() {
        kept.insert(0, line);
        if !fits(&with(&kept)) {
            kept.remove(0);
            // A line too long to show at all is passed over; otherwise the older ones go.
            if fits(&with(&[line])) {
                break;
            }
        }
    }
    with(&kept)
}

/// The text itself, with the first `settings` settings and `lines` of the log.
fn write(facts: &Facts, settings: usize, lines: &[&str], lines_dropped: usize, unknown: usize) -> String {
    let known = |text: &Option<String>| text.as_deref().and_then(plain).unwrap_or_else(|| "unknown".to_owned());
    let mut out = String::from("BeastQuest problem report\n\n");
    let _ = writeln!(
        out,
        "App version: {} (build {})",
        plain(&facts.app_version).unwrap_or_else(|| "unknown".to_owned()),
        known(&facts.app_build)
    );
    let _ = writeln!(out, "{SYSTEM}: {}", known(&facts.macos_version));
    let _ = writeln!(out, "Chip: {}", known(&facts.chip));
    let _ = writeln!(out, "Memory: {}", size(facts.memory_bytes, 1 << 30, "GB"));
    let _ = writeln!(out, "App memory use: {}", size(facts.app_memory_bytes, 1 << 20, "MB"));
    let tabs = facts.open_tabs.map_or_else(|| "unknown".to_owned(), |n| n.to_string());
    let _ = writeln!(out, "Open tabs: {tabs}");
    let _ = writeln!(
        out,
        "C# helper: {}",
        match (facts.helper_running, facts.helper_ready) {
            (true, _) => "on, running a script",
            (false, true) => "on, no script running",
            (false, false) => "off (not available)",
        }
    );
    let _ = writeln!(out, "AI Control: {}", facts.ai_control.map_or("off (not in this build)", on_off));
    let mut room = settings;
    for (title, rows) in [("Game options (this tab)", &facts.game_options), ("Performance", &facts.performance)] {
        let _ = writeln!(out, "\n{title}");
        if rows.is_empty() {
            out.push_str("unknown\n");
        }
        for (label, value) in rows.iter().take(room) {
            let _ = writeln!(out, "{label}: {}", plain(value).unwrap_or_else(|| "unknown".to_owned()));
        }
        let left_out = rows.len().saturating_sub(room);
        if left_out > 0 {
            let _ = writeln!(out, "Settings left out to keep this short: {left_out}");
        }
        room = room.saturating_sub(rows.len());
    }

    out.push_str("\nLast errors and warnings (\"...\" marks details left out)\n");
    if lines_dropped > 0 {
        let _ = writeln!(out, "Older lines left out to keep this short: {lines_dropped}");
    } else if lines.is_empty() {
        out.push_str("none\n");
    }
    for line in lines {
        let _ = writeln!(out, "{line}");
    }
    let _ = writeln!(out, "Other log lines, not shown: {unknown}");
    out
}

/// A log line as the report may show it, or `None` when it is not one of [`KNOWN_LINES`].
pub fn safe_line(line: &str) -> Option<String> {
    let (time, message) = split_time(line)?;
    let text = KNOWN_LINES.iter().find_map(|shape| fill(shape, message))?;
    Some(format!("{time} {text}"))
}

/// `[12:34:56] message` as (`12:34:56`, message).
fn split_time(line: &str) -> Option<(&str, &str)> {
    let (time, message) = line.strip_prefix('[')?.split_once("] ")?;
    let clock = time.len() == 8
        && time.bytes().enumerate().all(|(i, b)| if i == 2 || i == 5 { b == b':' } else { b.is_ascii_digit() });
    clock.then_some((time, message))
}

/// `shape` with its numbers taken from `message`, when `message` has that shape. Nothing else of
/// `message` is in the result. The end is loose: some of our lines go on after what is known.
fn fill(shape: &str, message: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = message;
    let mut shape = shape;
    // The slot waiting for the literal that ends it: `Some(true)` for a number.
    let mut slot: Option<bool> = None;
    loop {
        let at = [shape.find("{}"), shape.find("{n}")].into_iter().flatten().min();
        let literal = &shape[..at.unwrap_or(shape.len())];
        match slot {
            None => rest = rest.strip_prefix(literal)?,
            Some(number) => {
                let end = if literal.is_empty() && at.is_none() { rest.len() } else { rest.find(literal)? };
                if number { out.push_str(short_number(&rest[..end])?) } else { out.push_str("...") }
                rest = &rest[end + literal.len()..];
            }
        }
        out.push_str(literal);
        let Some(at) = at else { return Some(out) };
        let number = shape[at..].starts_with("{n}");
        slot = Some(number);
        shape = &shape[at + if number { 3 } else { 2 }..];
    }
}

fn short_number(text: &str) -> Option<&str> {
    (!text.is_empty() && text.len() <= 9 && text.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

/// A fact as shown: one short line of letters, digits and a little punctuation (never `/`, `@`
/// or `~`, so no path or address), or `None`.
fn plain(text: &str) -> Option<String> {
    let text = text.trim();
    let ok = !text.is_empty()
        && text.len() <= 60
        && text.chars().all(|c| c.is_ascii_alphanumeric() || " .,-+()%".contains(c));
    ok.then(|| text.to_owned())
}

fn size(bytes: Option<u64>, unit: u64, name: &str) -> String {
    bytes.map_or_else(|| "unknown".to_owned(), |b| format!("{} {name}", b / unit))
}

/// What the report calls the system.
const SYSTEM: &str = if cfg!(target_os = "linux") { "Linux" } else { "macOS" };

/// `CFBundleVersion` from the Info.plist beside the running app.
#[cfg(not(target_os = "linux"))]
fn bundle_build() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let plist = std::fs::read_to_string(exe.parent()?.parent()?.join("Info.plist")).ok()?;
    plist_build(&plist)
}

/// The package the running app came in.
#[cfg(target_os = "linux")]
fn bundle_build() -> Option<String> {
    if crate::home_path::appimage().is_some() {
        return Some("AppImage".to_owned());
    }
    std::env::current_exe().ok()?.starts_with("/usr/").then(|| "deb".to_owned())
}

#[cfg(any(not(target_os = "linux"), test))]
fn plist_build(plist: &str) -> Option<String> {
    let after = plist.split_once("<key>CFBundleVersion</key>")?.1;
    let value = after.trim_start().strip_prefix("<string>")?.split_once("</string>")?.0;
    plain(value)
}

#[cfg(target_os = "macos")]
fn sysctl_bytes(name: &str) -> Option<Vec<u8>> {
    let name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 256];
    let mut len = buf.len();
    // SAFETY: `buf` is `len` bytes long and `name` ends in NUL; the kernel writes at most `len`
    // bytes and sets `len` to how many it wrote. Nothing is set (null new value).
    let status = unsafe {
        libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
    };
    (status == 0).then(|| {
        buf.truncate(len);
        buf
    })
}

#[cfg(target_os = "macos")]
fn sysctl_text(name: &str) -> Option<String> {
    let bytes = sysctl_bytes(name)?;
    plain(std::str::from_utf8(&bytes).ok()?.trim_end_matches('\0'))
}

#[cfg(target_os = "macos")]
fn sysctl_u64(name: &str) -> Option<u64> {
    Some(u64::from_ne_bytes(sysctl_bytes(name)?.try_into().ok()?))
}

#[cfg(target_os = "macos")]
fn system_version() -> Option<String> {
    sysctl_text("kern.osproductversion")
}

#[cfg(target_os = "macos")]
fn chip() -> Option<String> {
    sysctl_text("machdep.cpu.brand_string")
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> Option<u64> {
    sysctl_u64("hw.memsize")
}

#[cfg(target_os = "linux")]
fn system_version() -> Option<String> {
    os_release_name(&std::fs::read_to_string("/etc/os-release").ok()?)
}

#[cfg(target_os = "linux")]
fn chip() -> Option<String> {
    cpuinfo_model(&std::fs::read_to_string("/proc/cpuinfo").ok()?)
}

#[cfg(target_os = "linux")]
fn memory_bytes() -> Option<u64> {
    meminfo_total(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn system_version() -> Option<String> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn chip() -> Option<String> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn memory_bytes() -> Option<u64> {
    None
}

/// The distribution's name and version, such as "Ubuntu 22.04" (`os-release`). A rolling
/// distribution has a name only.
#[cfg(any(target_os = "linux", test))]
fn os_release_name(text: &str) -> Option<String> {
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
            .filter(|v| !v.is_empty())
    };
    let name = value("NAME")?;
    plain(&value("VERSION_ID").map_or_else(|| name.clone(), |version| format!("{name} {version}")))
}

/// The processor's name from `/proc/cpuinfo`, without what [`plain`] would turn away
/// ("Intel(R) Core(TM) i5 CPU @ 3.10GHz" keeps everything before the speed).
#[cfg(any(target_os = "linux", test))]
fn cpuinfo_model(text: &str) -> Option<String> {
    let (_, name) = text.lines().find(|line| line.starts_with("model name"))?.split_once(':')?;
    plain(name.split('@').next()?)
}

/// All the memory the system has, in bytes, from `/proc/meminfo`.
#[cfg(any(target_os = "linux", test))]
fn meminfo_total(text: &str) -> Option<u64> {
    let kb = text.lines().find_map(|line| line.strip_prefix("MemTotal:"))?;
    kb.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?.checked_mul(1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One of each thing a report must never hold.
    const SECRETS: &[&str] = &[
        "Secretlogin",
        "Heroname",
        "Hidden Guild",
        "hunter2pass",
        "tok_9f8e7d6c5b",
        "meet me at yulgar",
        "Otherplayer",
        "203.0.113.77",
        "/Users/someone",
        "someone",
    ];

    fn stamp(message: &str) -> String {
        format!("[12:34:56] {message}")
    }

    /// Every known line with `secret` in each open slot, then lines the app writes that hold
    /// private things, then lines made to look like known ones.
    fn hostile_log(secret: &str) -> Vec<String> {
        let mut log: Vec<String> = KNOWN_LINES
            .iter()
            .map(|shape| stamp(&shape.replace("{}", secret).replace("{n}", "7")))
            .collect();
        // A name where a number belongs drops the line.
        log.extend(KNOWN_LINES.iter().filter(|s| s.contains("{n}")).map(|s| stamp(&s.replace("{n}", secret))));
        for text in [
            "[Login] Connected as {}",
            "[MultiLaunch] Logging in as `{}`...",
            "[MultiLaunch] Connecting `{}` to `{}`...",
            "[AutoRelogin] Connected to `{}`",
            "[Server] {}",
            "[Script] {}",
            "[Script] [Bot] Stopped: {}",
            "[Plugin:chat] {}",
            "[Follower] Ignored a command from \"{}\": only the player in Who to follow is obeyed.",
            "----\n==> [STAFF | 60/red | {}] <==\n----",
            "{}",
            "ERROR {}",
            "[Bot] Stopped (logged out, auto-relogin disabled) {}",
            "[Bot] Stopped: x\n[12:34:57] {}",
        ] {
            log.push(stamp(&text.replace("{}", secret)));
        }
        log.push(format!("[{secret}] [Bot] Stopped: x"));
        log.push(format!("{secret} [Bot] Stopped: x"));
        log.push(secret.to_owned());
        log
    }

    #[test]
    fn a_report_never_holds_anything_private() {
        for secret in SECRETS {
            let log = hostile_log(secret);
            // One line at a time too, so the cap on shown lines hides nothing.
            for line in &log {
                let shown = safe_line(line).unwrap_or_default();
                assert!(!shown.contains(secret), "{secret:?} got through: {line:?} -> {shown:?}");
            }
            let mut options = BotOptions::default();
            options.follow_enabled = true;
            options.follow_player = (*secret).to_owned();
            options.lag_killer_image = Some(format!("{secret}/picture.png"));
            let facts = Facts { game_options: game_options(&options), ..Facts::from_system() };
            let report = build(&facts, &log);
            assert!(!report.contains(secret), "{secret:?} is in the report:\n{report}");
            assert!(report.contains("Last errors and warnings"));
        }
    }

    #[test]
    fn known_warnings_show_in_our_words_with_only_plain_numbers_kept() {
        for (line, shown) in [
            ("[Bot] Stopped: Heroname died", "12:34:56 [Bot] Stopped: ..."),
            ("[Quest] Failed to accept 4432: quest not loaded", "12:34:56 [Quest] Failed to accept 4432: quest not loaded"),
            ("[Maid] Stopping: failed to goto `Heroname` 3/5 times", "12:34:56 [Maid] Stopping: failed to goto `...` 3/5 times"),
            ("[Action joinMap] worker stopped: gone", "12:34:56 [Action ...] worker stopped: ..."),
            ("[Drop filter] Could not pick up Sword: full", "12:34:56 [Drop filter] Could not pick up ...: ..."),
        ] {
            assert_eq!(safe_line(&stamp(line)).as_deref(), Some(shown));
        }
        for line in ["[Bot] Started (3 commands)", "[Login] Connected as Heroname", "[Quest] Failed to accept 203.0.113.77: quest not loaded"] {
            assert_eq!(safe_line(&stamp(line)), None, "{line}");
        }
    }

    #[test]
    fn the_last_lines_are_shown_and_the_rest_counted() {
        let mut log: Vec<String> = (0..MAX_LOG_LINES + 5).map(|i| stamp(&format!("[Bot] Stopped: {i}"))).collect();
        log.insert(0, stamp("[Quest] Failed to accept 4: quest not loaded"));
        log.push(stamp("[Login] Connected as Heroname"));
        let report = build(&Facts::default(), &log);
        assert_eq!(report.matches("[Bot] Stopped: ...").count(), MAX_LOG_LINES, "{report}");
        assert!(!report.contains("quest not loaded") && !report.contains("left out to keep"), "{report}");
        assert!(report.contains("Other log lines, not shown: 1"));
        assert!(build(&Facts::default(), &[]).contains("none\n"));
    }

    fn length(report: &str) -> usize {
        report.encode_utf16().count()
    }

    fn quest_log(lines: usize) -> Vec<String> {
        (0..lines).map(|i| stamp(&format!("[Quest] Failed to accept {}: quest not loaded", 100_000 + i))).collect()
    }

    /// Facts as a full report has them, with every value as long as `value`.
    fn full_facts(value: &str) -> Facts {
        let long = |rows: Vec<(&'static str, String)>| rows.into_iter().map(|(l, _)| (l, value.to_owned())).collect();
        Facts {
            app_version: value.to_owned(),
            app_build: Some(value.to_owned()),
            macos_version: Some(value.to_owned()),
            chip: Some(value.to_owned()),
            memory_bytes: Some(u64::MAX),
            app_memory_bytes: Some(u64::MAX),
            open_tabs: Some(usize::MAX),
            game_options: long(game_options(&BotOptions::default())),
            performance: vec![("Slow down in background", value.to_owned()); 6],
            helper_ready: false,
            helper_running: false,
            ai_control: None,
        }
    }

    #[test]
    fn a_long_log_loses_its_oldest_lines_whole_and_says_how_many() {
        let facts = full_facts("on");
        // Five lines more than a report ever shows: those are not in the count.
        let log = quest_log(MAX_LOG_LINES + 5);
        let report = build(&facts, &log);
        assert!(length(&report) <= MAX_LEN, "{}", length(&report));
        let shown: Vec<&str> = report.lines().filter(|l| l.contains("[Quest]")).collect();
        let newest: Vec<String> = log[log.len() - shown.len()..].iter().filter_map(|l| safe_line(l)).collect();
        assert_eq!(shown, newest, "the newest lines, whole and in order");
        assert!(shown.len() > 5 && shown.len() < MAX_LOG_LINES, "{}", shown.len());
        let left_out = MAX_LOG_LINES - shown.len();
        assert!(report.contains(&format!("\nOlder lines left out to keep this short: {left_out}\n")), "{report}");
        // One more line would not have fit.
        assert!(length(&report) + newest[0].len() + 1 > MAX_LEN, "room was left: {}", length(&report));
        assert!(report.contains("Slow down in background: on"), "settings stay");
        assert!(!report.contains("Settings left out"));
    }

    #[test]
    fn the_limit_holds_with_the_longest_values_and_lines() {
        let longest = "W".repeat(60);
        assert_eq!(plain(&longest).as_deref(), Some(longest.as_str()));
        assert_eq!(plain(&"W".repeat(61)), None, "a longer value is never shown");
        let mut facts = full_facts(&longest);
        // Many more settings than there are today.
        facts.performance = vec![("Slow down in background", longest); 60];
        for lines in [0, 1, MAX_LOG_LINES, 500] {
            let report = build(&facts, &quest_log(lines));
            assert!(length(&report) <= MAX_LEN, "{lines} lines: {}", length(&report));
            assert!(report.contains("App version: WWW") && report.contains("AI Control: "), "{report}");
            let settings = report.lines().filter(|l| l.ends_with("WWW") && !l.starts_with(SYSTEM) && !l.starts_with("Chip"));
            let counted: usize = report
                .lines()
                .filter_map(|l| l.strip_prefix("Settings left out to keep this short: ")?.parse::<usize>().ok())
                .sum();
            assert_eq!(settings.count() + counted, facts.game_options.len() + 60, "every setting shown or counted");
        }
        // Every known warning at its longest.
        for shape in KNOWN_LINES {
            let line = stamp(&shape.replace("{}", "x").replace("{n}", "999999999"));
            let report = build(&full_facts("on"), &vec![line; MAX_LOG_LINES]);
            assert!(length(&report) <= MAX_LEN, "{shape}: {}", length(&report));
        }
    }

    #[test]
    fn a_line_that_can_not_fit_is_left_out_whole_and_counted() {
        let facts = full_facts("on");
        let lines = ["12:00:01 first".to_owned(), "12:00:02 second".to_owned(), "x".repeat(MAX_LEN)];
        let report = fit(&facts, &lines, 3);
        assert!(length(&report) <= MAX_LEN && !report.contains("xx"), "{report}");
        assert!(report.contains("short: 1\n12:00:01 first\n12:00:02 second\nOther log lines, not shown: 3"), "{report}");
        // Counted in UTF-16 units: each of these is two.
        let emoji = ["\u{1F600}".repeat(MAX_LEN / 2)];
        let report = fit(&facts, &emoji, 0);
        assert!(!report.contains('\u{1F600}') && report.contains("short: 1\n"), "{report}");
    }

    #[test]
    fn the_report_says_every_fact() {
        let mut options = BotOptions::default();
        options.hide_players = true;
        let facts = Facts {
            app_version: "1.0.0".into(),
            app_build: Some("42".into()),
            macos_version: Some("27.2".into()),
            chip: Some("Apple M4 Pro".into()),
            memory_bytes: Some(24 << 30),
            app_memory_bytes: Some(812 << 20),
            open_tabs: Some(3),
            game_options: game_options(&options),
            performance: vec![("Render scale", "85%".into())],
            helper_ready: true,
            helper_running: false,
            ai_control: Some(false),
        };
        let report = build(&facts, &[]);
        let system = format!("{SYSTEM}: 27.2");
        for row in [
            "App version: 1.0.0 (build 42)",
            &system,
            "Chip: Apple M4 Pro",
            "Memory: 24 GB",
            "App memory use: 812 MB",
            "Open tabs: 3",
            "C# helper: on, no script running",
            "AI Control: off",
            "Hide players: on",
            "Walk speed: 8",
            "Render scale: 85%",
        ] {
            assert!(report.lines().any(|l| l == row), "missing {row:?} in:\n{report}");
        }
    }

    #[test]
    fn a_fact_that_looks_like_a_path_or_address_is_not_shown() {
        for bad in ["/Users/someone", "~/x", "a@b.c", "one\ntwo", ""] {
            assert_eq!(plain(bad), None, "{bad:?}");
        }
        let plist = "<key>CFBundleVersion</key>\n    <string>1.0.0</string>";
        assert_eq!(plist_build(plist).as_deref(), Some("1.0.0"));
        assert_eq!(plist_build("<key>CFBundleVersion</key><string>/Users/x</string>"), None);
    }

    /// Mac only: it asks the real macOS for its version and chip. Linux has its own test.
    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_answers() {
        let facts = Facts::from_system();
        assert!(facts.macos_version.is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())));
        assert!(facts.chip.is_some());
        assert!(facts.memory_bytes.is_some_and(|b| b >= 1 << 30));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn this_linux_system_answers() {
        let facts = Facts::from_system();
        assert!(facts.macos_version.is_some());
        assert!(facts.memory_bytes.is_some_and(|b| b >= 1 << 30));
    }

    #[test]
    fn linux_facts_are_read_as_plain_words() {
        let release = "PRETTY_NAME=\"Ubuntu 22.04.5 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"22.04\"\n";
        assert_eq!(os_release_name(release).as_deref(), Some("Ubuntu 22.04"));
        assert_eq!(os_release_name("NAME='Arch Linux'\n").as_deref(), Some("Arch Linux"));
        assert_eq!(os_release_name("NAME=\"/home/x\"\n"), None);
        assert_eq!(os_release_name(""), None);
        let cpu = "processor\t: 0\nmodel name\t: Intel(R) Core(TM) i5-2400 CPU @ 3.10GHz\n";
        assert_eq!(cpuinfo_model(cpu).as_deref(), Some("Intel(R) Core(TM) i5-2400 CPU"));
        assert_eq!(cpuinfo_model("processor : 0\n"), None);
        assert_eq!(meminfo_total("MemTotal:       16384000 kB\nMemFree: 1 kB\n"), Some(16_384_000 * 1024));
        assert_eq!(meminfo_total("MemFree: 1 kB\n"), None);
    }

    /// A warning reworded in the source would silently stop showing up in reports.
    #[test]
    fn every_known_line_is_still_written_somewhere() {
        fn read(dir: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    read(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("bot/src/report.rs") {
                    out.extend(std::fs::read_to_string(&path).unwrap().lines().map(str::to_owned));
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_owned();
        let mut lines = Vec::new();
        for dir in ["bot/src", "egui_ui/src", "app/src"] {
            read(&root.join(dir), &mut lines);
        }
        for shape in KNOWN_LINES {
            let parts: Vec<&str> = shape.split("{}").flat_map(|p| p.split("{n}")).filter(|p| !p.trim().is_empty()).collect();
            let written = lines.iter().any(|line| {
                let mut rest = line.as_str();
                parts.iter().all(|part| match rest.find(part) {
                    Some(at) => {
                        rest = &rest[at + part.len()..];
                        true
                    }
                    None => false,
                })
            });
            assert!(written, "no source line writes {shape:?}");
        }
    }
}

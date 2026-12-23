//! The text of a problem report ("Report a problem" in About and Help).
//!
//! The report is posted on a public page, so it is built from an allow-list. Facts are numbers,
//! switches and fixed words. A log line is never copied: it is matched against [`KNOWN_LINES`],
//! the app's own warnings, and the report shows our wording of that warning with everything that
//! varied (names, servers, paths, error text) replaced by `...`. Only the time and short plain
//! numbers marked `{n}` come from the line. A line that matches nothing is counted, not shown.

use crate::options::{BotOptions, OptionField};
use std::fmt::Write as _;

/// How many log lines a report shows, newest last.
pub const MAX_LOG_LINES: usize = 30;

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
    /// `CFBundleVersion` of the running app; `None` outside an app bundle.
    pub app_build: Option<String>,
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
            macos_version: sysctl_text("kern.osproductversion"),
            chip: sysctl_text("machdep.cpu.brand_string"),
            memory_bytes: sysctl_u64("hw.memsize"),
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

/// The whole report. `log` is the debug log, oldest first.
pub fn build(facts: &Facts, log: &[String]) -> String {
    let known = |text: &Option<String>| text.as_deref().and_then(plain).unwrap_or_else(|| "unknown".to_owned());
    let mut out = String::from("BeastQuest problem report\n\n");
    let _ = writeln!(
        out,
        "App version: {} (build {})",
        plain(&facts.app_version).unwrap_or_else(|| "unknown".to_owned()),
        known(&facts.app_build)
    );
    let _ = writeln!(out, "macOS: {}", known(&facts.macos_version));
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
    for (title, rows) in [("Game options (this tab)", &facts.game_options), ("Performance", &facts.performance)] {
        let _ = writeln!(out, "\n{title}");
        if rows.is_empty() {
            out.push_str("unknown\n");
        }
        for (label, value) in rows {
            let _ = writeln!(out, "{label}: {}", plain(value).unwrap_or_else(|| "unknown".to_owned()));
        }
    }

    let shown: Vec<String> = log.iter().filter_map(|line| safe_line(line)).collect();
    out.push_str("\nLast errors and warnings (\"...\" marks details left out)\n");
    if shown.is_empty() {
        out.push_str("none\n");
    }
    for line in &shown[shown.len().saturating_sub(MAX_LOG_LINES)..] {
        let _ = writeln!(out, "{line}");
    }
    let left_out = log.len() - shown.len();
    let _ = writeln!(out, "Other log lines, not shown: {left_out}");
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

/// `CFBundleVersion` from the Info.plist beside the running app.
fn bundle_build() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let plist = std::fs::read_to_string(exe.parent()?.parent()?.join("Info.plist")).ok()?;
    plist_build(&plist)
}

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

#[cfg(not(target_os = "macos"))]
fn sysctl_bytes(_name: &str) -> Option<Vec<u8>> {
    None
}

fn sysctl_text(name: &str) -> Option<String> {
    let bytes = sysctl_bytes(name)?;
    plain(std::str::from_utf8(&bytes).ok()?.trim_end_matches('\0'))
}

fn sysctl_u64(name: &str) -> Option<u64> {
    Some(u64::from_ne_bytes(sysctl_bytes(name)?.try_into().ok()?))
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
        let mut log: Vec<String> =
            (0..MAX_LOG_LINES + 5).map(|i| stamp(&format!("[Quest] Failed to accept {i}: quest not loaded"))).collect();
        log.push(stamp("[Login] Connected as Heroname"));
        let report = build(&Facts::default(), &log);
        assert_eq!(report.matches("quest not loaded").count(), MAX_LOG_LINES);
        assert!(!report.contains("accept 4:") && report.contains("accept 5:") && report.contains("accept 34:"));
        assert!(report.contains("Other log lines, not shown: 1"));
        assert!(build(&Facts::default(), &[]).contains("none\n"));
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
        for row in [
            "App version: 1.0.0 (build 42)",
            "macOS: 27.2",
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

    #[cfg(target_os = "macos")]
    #[test]
    fn this_mac_answers() {
        let facts = Facts::from_system();
        assert!(facts.macos_version.is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit())));
        assert!(facts.chip.is_some());
        assert!(facts.memory_bytes.is_some_and(|b| b >= 1 << 30));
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

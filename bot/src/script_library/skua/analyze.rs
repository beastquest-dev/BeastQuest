//! The plain-words preview of a Skua C# script, built from the script file's own text; its
//! includes (such as `CoreBots.cs`) add only their reach outside the game and their file use
//! (`include_flags`). It is what the owner approves before a first run; the runtime guards (the
//! sandbox, capabilities, the blocked shop list) are what actually hold.
//!
//! Lines are matched by the call names community scripts use (`Core.KillMonster`,
//! `Bot.Shops.Load`, `Core.BuyItem`, ...). Comments are skipped. A shop ID on the blocked list
//! blocks the script.

use crate::script_library::risk::{RiskCounts, RiskFlag, RiskKind, RiskLevel, ScriptReport, blocked_shop};
use std::path::Path;

/// Longest code excerpt shown in a step line.
const MAX_EXCERPT: usize = 110;

struct Rule {
    /// Any of these, found in a code line, matches.
    needles: &'static [&'static str],
    what: &'static str,
    flag: Option<(RiskLevel, RiskKind, &'static str)>,
}

const RULES: &[Rule] = &[
    Rule {
        needles: &["Shops.Load(", "Core.Load(", "LoadShop("],
        what: "Opens a shop",
        flag: Some((RiskLevel::High, RiskKind::ShopLoad, "Opens a shop by its ID. Needs this script's trade grant.")),
    },
    Rule {
        needles: &["BuyItem(", "Shops.BuyItem(", "BuyAllMerge(", "Adv.BuyItem("],
        what: "Buys",
        flag: Some((RiskLevel::High, RiskKind::Buy, "Buys from a shop (spends gold or ACs). Needs this script's trade grant.")),
    },
    Rule {
        needles: &["SellItem(", "Shops.SellItem("],
        what: "Sells",
        flag: Some((RiskLevel::High, RiskKind::Sell, "Sells items. Needs this script's trade grant.")),
    },
    Rule {
        needles: &["ToBank(", "ToInventory(", "Unbank(", "Bank.ToInventory(", "Inventory.ToBank(", "BankAll",
            "Bank.Swap(", "Bank.EnsureSwap(", "Bank.Load("],
        what: "Moves bank items",
        flag: Some((RiskLevel::Medium, RiskKind::Bank, "Moves items between the bank and the inventory. Needs this script's trade grant.")),
    },
    Rule {
        needles: &["Send.Packet(", "Send.ClientPacket(", "Send.PacketSpam(", "Send.ClientPacketSpam(", "\"%xt%"],
        what: "Sends a raw game message",
        flag: Some((RiskLevel::High, RiskKind::RawPacket, "Sends a raw game message. A raw message can also buy, sell or move items.")),
    },
    Rule {
        needles: &["HttpClient", "WebClient", "WebRequest", "Process.Start", "TcpClient", "new Socket(", "DllImport", "Dns."],
        what: "Reaches outside the game",
        flag: Some((RiskLevel::High, RiskKind::OutsideGame, "Reaches outside the game (web, another program or native code). The C# helper blocks network use outside BeastQuest.")),
    },
    Rule {
        needles: &[
            "File.", "Directory.", "FileStream", "StreamReader(", "StreamWriter(", "FileInfo(", "DirectoryInfo(",
            "Environment.GetFolderPath", "Environment.GetEnvironmentVariable",
        ],
        what: "Uses files",
        flag: Some((RiskLevel::Low, RiskKind::Files, "Reads or writes files. The C# helper's sandbox only lets it reach its own folders and the scripts.")),
    },
    Rule {
        needles: &["Core.Join(", "Map.Join(", "Core.JumpWait(", "Map.Jump("],
        what: "Travels",
        flag: None,
    },
    Rule {
        needles: &["KillMonster(", "HuntMonster(", "Kill.Monster(", "Hunt.Monster(", "Hunt.ForItem(", "Combat.Attack("],
        what: "Fights",
        flag: None,
    },
    Rule {
        needles: &["EnsureAccept(", "EnsureComplete(", "EnsureCompleteChoose(", "Quests.Accept(", "Quests.Complete(", "RegisterQuests("],
        what: "Quests",
        flag: None,
    },
    Rule {
        needles: &["AddDrop(", "Drops.Add("],
        what: "Picks up drops",
        flag: None,
    },
];

// Interpolation expressions can themselves contain strings and comments. Keep
// the enclosing literals on a stack, including across physical lines.
#[derive(Clone, Copy)]
enum Literal {
    Quoted(u8),
    Verbatim,
    Raw(usize),
}

#[derive(Clone, Copy)]
enum Frame {
    Block,
    Text(Literal, usize), // Number of braces opening a hole, zero for plain text.
    Hole(usize),
    Group(u8),
    Format(usize),
}

/// Keep literals, stripping only comments in code. All slice boundaries are
/// at ASCII delimiters or the end of the line, even after a backslash.
fn code_part(line: &str, stack: &mut Vec<Frame>) -> String {
    use Frame::{Block, Format, Group, Hole, Text};
    use Literal::{Quoted, Raw, Verbatim};
    let mut out = String::new();
    let mut start = 0;
    let mut i = 0;
    while i < line.len() {
        let rest = &line.as_bytes()[i..];
        let c = rest[0];
        let run = |ch| rest.iter().take_while(|&&b| b == ch).count();
        let mut advance = 1;
        match stack.last().copied() {
            Some(Block) => {
                if rest.starts_with(b"*/") {
                    stack.pop();
                    advance = 2;
                    start = i + advance;
                }
            }
            Some(Text(kind, braces)) if braces > 0 && c == b'{' => {
                advance = run(b'{');
                // Regular and verbatim strings escape a brace by doubling it.
                let opens = match kind {
                    Raw(_) => advance >= braces,
                    _ => advance % 2 == 1,
                };
                if opens { stack.push(Hole(braces)); }
            }
            Some(Text(kind, _)) => match kind {
                Quoted(_) if c == b'\\' => advance = 2,
                Quoted(q) if c == q => { stack.pop(); }
                Verbatim if rest.starts_with(b"\"\"") => advance = 2,
                Verbatim if c == b'"' => { stack.pop(); }
                Raw(n) if c == b'"' => {
                    advance = run(b'"');
                    if advance >= n { stack.pop(); }
                }
                _ => {}
            },
            Some(Hole(n) | Format(n)) if c == b'}' => {
                advance = rest.iter().take(n).take_while(|&&b| b == b'}').count();
                if advance == n { stack.pop(); }
            }
            // A top-level colon starts literal format text, such as yyyy//MM.
            // Colons in named arguments or parenthesized expressions do not.
            Some(Format(_)) => {}
            Some(Hole(n)) if c == b':' => {
                stack.pop();
                stack.push(Format(n));
            }
            Some(Group(close)) if c == close => { stack.pop(); }
            Some(Hole(_) | Group(_)) if c == b'(' => stack.push(Group(b')')),
            Some(Hole(_) | Group(_)) if c == b'[' => stack.push(Group(b']')),
            Some(Hole(_) | Group(_)) if c == b'{' => stack.push(Group(b'}')),
            _ if rest.starts_with(b"//") => {
                out.push_str(&line[start..i]);
                return out;
            }
            _ if rest.starts_with(b"/*") => {
                out.push_str(&line[start..i]);
                stack.push(Block);
                advance = 2;
            }
            _ if c == b'\'' => stack.push(Text(Quoted(c), 0)),
            _ if rest.starts_with(b"@$\"") || rest.starts_with(b"$@\"") => {
                stack.push(Text(Verbatim, 1));
                advance = 3;
            }
            _ if rest.starts_with(b"@\"") => {
                stack.push(Text(Verbatim, 0));
                advance = 2;
            }
            _ if c == b'$' || c == b'"' => {
                let dollars = run(b'$');
                let quotes = rest[dollars..].iter().take_while(|&&b| b == b'"').count();
                advance = dollars;
                if quotes >= 3 {
                    stack.push(Text(Raw(quotes), dollars));
                    advance += quotes;
                } else if quotes > 0 {
                    stack.push(Text(Quoted(b'"'), dollars));
                    advance += 1;
                }
            }
            _ => {}
        }
        i += advance;
    }
    if !matches!(stack.last(), Some(Block)) {
        out.push_str(&line[start..]);
    }
    // A regular literal cannot span lines, but an expression inside it can.
    if matches!(stack.last(), Some(Text(Quoted(_), _))) { stack.pop(); }
    out
}

/// The whole-number arguments of the first call to `needle` on the line.
fn int_args(code: &str, needle: &str) -> Vec<i64> {
    let Some((_, rest)) = code.split_once(needle) else {
        return Vec::new();
    };
    let inside = rest.split_once(')').map_or(rest, |(args, _)| args);
    inside
        .split(',')
        .filter_map(|a| a.trim().parse::<i64>().ok())
        .collect()
}

fn excerpt(code: &str) -> String {
    let t = code.trim();
    if t.chars().count() <= MAX_EXCERPT {
        t.to_string()
    } else {
        format!("{}...", t.chars().take(MAX_EXCERPT).collect::<String>())
    }
}

/// Most flags listed per included file and kind, so CoreBots does not flood the preview.
const MAX_INCLUDE_FLAGS_PER_KIND: usize = 3;

/// The flags an included file adds to the preview: only reach outside the game and file use
/// (shop and trade calls in a shared include are definitions every script carries; whether
/// they run is held by the trade grant at run time).
pub(crate) fn include_flags(text: &str, rel: &str) -> Vec<RiskFlag> {
    let mut out: Vec<RiskFlag> = Vec::new();
    let mut stripper = Stripper::new(text);
    for (n, line) in source_lines(text).enumerate() {
        let code = stripper.code(line);
        for rule in RULES {
            let Some((level, kind, reason)) = rule.flag else {
                continue;
            };
            if !matches!(kind, RiskKind::OutsideGame | RiskKind::Files)
                || !rule.needles.iter().any(|needle| code.contains(needle))
                || out.iter().filter(|f| f.kind == kind).count() >= MAX_INCLUDE_FLAGS_PER_KIND
            {
                continue;
            }
            out.push(RiskFlag {
                step: None,
                level,
                kind,
                reason: format!("In {rel} line {}: {reason}", n + 1),
            });
        }
    }
    out
}

/// Count all calls, including multiple calls on one line or split by whitespace.
/// The preview's cap and its restriction to files and outside access do not apply.
pub(crate) fn helper_risk(text: &str) -> RiskCounts {
    let mut counts = RiskCounts::default();
    let mut stripper = Stripper::new(text);
    let mut code = String::with_capacity(text.len());
    for line in source_lines(text) {
        code.extend(stripper.code(line).chars().filter(|c| !c.is_whitespace()));
    }
    for rule in RULES {
        let Some((_, kind, _)) = rule.flag else { continue };
        // Overlapping spellings (Shops.BuyItem and BuyItem) are one call.
        let mut ends = Vec::new();
        for needle in rule.needles {
            let needle = needle.replace(' ', "");
            for (at, _) in code.match_indices(&needle) {
                // The literal payload of Send.Packet is not a second call.
                if needle == "\"%xt%" && rule.needles.iter().any(|call| {
                    call.ends_with('(') && code[..at].trim_end_matches('$').ends_with(call)
                }) {
                    continue;
                }
                ends.push(at + needle.len());
            }
        }
        ends.sort_unstable();
        ends.dedup();
        for _ in ends { counts.add(kind); }
    }
    counts
}

/// Strips the comments of one file, line by line. The compiler reads `#` lines by other rules:
/// `#region /*` opens no comment, and text skipped by `#if` is never lexed, so an opener in
/// either must not hide the code after it.
struct Stripper {
    stack: Vec<Frame>,
    /// The file uses `#if`. Which parts are skipped is not known here, so nothing is stripped.
    keep_all: bool,
}

impl Stripper {
    fn new(text: &str) -> Self {
        let keep_all = source_lines(text).any(|l| directive(l).is_some_and(|d| d.starts_with("if")));
        Self { stack: Vec::new(), keep_all }
    }

    fn code(&mut self, line: &str) -> String {
        let in_literal = matches!(self.stack.last(), Some(Frame::Block | Frame::Text(..) | Frame::Format(_)));
        if self.keep_all || (!in_literal && directive(line).is_some()) {
            return line.to_string();
        }
        code_part(line, &mut self.stack)
    }
}

/// What follows the `#` of a preprocessor line.
fn directive(line: &str) -> Option<&str> {
    let line = line.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    line.strip_prefix('#').map(str::trim_start)
}

// C# also ends line comments at bare CR, next line and Unicode separators.
fn source_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| line.split(['\r', '\u{85}', '\u{2028}', '\u{2029}']))
}

/// Builds the preview of a C# script. `path` names the file in the include line of the report.
pub fn analyze_cs(text: &str, path: &Path) -> ScriptReport {
    let mut report = ScriptReport::default();
    let mut flags = Vec::<FlagList>::new();
    let mut steps_left_out = 0usize;
    let mut includes = Vec::new();
    let mut stripper = Stripper::new(text);
    for (n, line) in source_lines(text).enumerate() {
        let line_no = n + 1;
        let trimmed = line.trim_start();
        if let Some(inc) = trimmed.strip_prefix("//cs_include") {
            includes.push(inc.trim().to_string());
        }
        let code = stripper.code(line);
        if code.trim().is_empty() {
            continue;
        }
        let mut described = false;
        for rule in RULES {
            let Some(needle) = rule.needles.iter().find(|n| code.contains(**n)) else {
                continue;
            };
            if !described {
                if report.steps.len() < MAX_LISTED_STEPS {
                    report.steps.push(format!("Line {line_no}: {}: {}", rule.what, excerpt(&code)));
                } else {
                    steps_left_out += 1;
                }
                described = true;
            }
            if let Some((level, kind, reason)) = rule.flag {
                // A blocked shop ID among a shop call's numbers blocks the whole script.
                let blocked = matches!(kind, RiskKind::ShopLoad | RiskKind::Buy)
                    .then(|| int_args(&code, needle).into_iter().find_map(|id| i32::try_from(id).ok().and_then(blocked_shop)))
                    .flatten();
                // `step` stays empty: the window labels steps "Step N", and here the place is a
                // line of the file, so the reason names it.
                let (level, kind, reason) = match &blocked {
                    Some(b) => (RiskLevel::Blocked, RiskKind::BlockedShop, b.reason),
                    None => (level, kind, reason),
                };
                // Counted per kind, so many lines of one kind never hide another.
                let i = flags.iter().position(|l| l.kind == kind).unwrap_or_else(|| {
                    flags.push(FlagList { kind, level, listed: 0, left_out: 0 });
                    flags.len() - 1
                });
                let list = &mut flags[i];
                list.level = list.level.max(level);
                if list.listed < MAX_LISTED_FLAGS {
                    list.listed += 1;
                    report.flags.push(RiskFlag { step: None, level, kind, reason: format!("Line {line_no}: {reason}") });
                } else {
                    list.left_out += 1;
                }
            }
        }
    }
    if steps_left_out > 0 {
        report.steps.push(format!("{steps_left_out} more lines are not listed."));
    }
    // The note has the kind of the lines it stands for, so it is also listed with the trades.
    report.flags.extend(flags.iter().filter(|l| l.left_out > 0).map(|l| RiskFlag {
        step: None,
        level: l.level,
        kind: l.kind,
        reason: format!("{} more lines do the same as the last one listed and are not shown.", l.left_out),
    }));
    let name = super::file_name(path);
    let mut head = vec![format!(
        "{name}: a Skua C# script. Steps below are read from this file; its includes add only what they do outside the game."
    )];
    if includes.is_empty() {
        head.push("Includes no other files.".into());
    } else {
        head.push(format!("Includes: {}", includes.join(", ")));
    }
    if report.steps.is_empty() {
        head.push("No game steps named in this file; it relies on its includes.".into());
    }
    head.append(&mut report.steps);
    report.steps = head;
    report
}

/// The most lines a preview lists as steps.
const MAX_LISTED_STEPS: usize = 5_000;
/// The most lines a preview lists for one kind of risk.
const MAX_LISTED_FLAGS: usize = 1_000;

/// How many lines of one kind of risk a preview lists and leaves out.
struct FlagList {
    kind: RiskKind,
    level: RiskLevel,
    listed: usize,
    left_out: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_script_lists_a_limited_number_of_lines_and_says_how_many_are_left_out() {
        let mut src = "Core.BuyItem(\"x\", 1, \"y\");\n".repeat(MAX_LISTED_STEPS + 7);
        src.push_str("Core.SellItem(\"Junk\");\n");
        let r = analyze_cs(&src, Path::new("Long.cs"));
        // Two lines of heading, the steps, and the note.
        assert_eq!(r.steps.len(), 2 + MAX_LISTED_STEPS + 1);
        assert_eq!(r.steps.last().unwrap(), "8 more lines are not listed.");
        let of = |kind| r.flags.iter().filter(|f| f.kind == kind).collect::<Vec<_>>();
        let buys = of(RiskKind::Buy);
        assert_eq!(buys.len(), MAX_LISTED_FLAGS + 1);
        assert!(buys.last().unwrap().reason.starts_with(&format!("{} more lines", MAX_LISTED_STEPS + 7 - MAX_LISTED_FLAGS)));
        // The one sale at the end still shows, and the grant still counts every line.
        assert_eq!(of(RiskKind::Sell).len(), 1);
        assert_eq!(helper_risk(&src).buy as usize, MAX_LISTED_STEPS + 7);
    }

    const FARM: &str = r#"//cs_include Scripts/CoreBots.cs
using Skua.Core.Interfaces;
public class FrogFarm
{
    public CoreBots Core => CoreBots.Instance;
    public void ScriptMain(IScriptInterface bot)
    {
        Core.SetOptions();
        // Core.BuyItem("battleon", 399, "Never");
        /* Bot.Send.Packet("%xt%zm%x%"); */
        Core.AddDrop("Frogzard Tongue");
        Core.KillMonster("greenguardwest", "West12", "Up", "Frogzard", "Frogzard Tongue", 5, false);
        Core.SetOptions(false);
    }
}
"#;

    #[test]
    fn a_plain_farm_has_steps_and_no_flags() {
        let r = analyze_cs(FARM, Path::new("/lib/FrogFarm.cs"));
        assert!(r.flags.is_empty(), "{:?}", r.flags);
        assert!(r.blocked_reason().is_none());
        assert!(r.steps.iter().any(|s| s.contains("Includes: Scripts/CoreBots.cs")), "{:?}", r.steps);
        assert!(r.steps.iter().any(|s| s.starts_with("Line 12: Fights")), "{:?}", r.steps);
        assert!(r.steps.iter().any(|s| s.starts_with("Line 11: Picks up drops")), "{:?}", r.steps);
        // The commented-out shop 399 and packet are not counted.
        assert!(!r.steps.iter().any(|s| s.contains("399") || s.contains("Packet")), "{:?}", r.steps);
    }

    #[test]
    fn shops_trade_bank_packets_and_outside_reach_are_flagged() {
        let src = "Core.BuyItem(\"arcangrove\", 211, \"Gravelyn's DoomFire Token\");\n\
                   Bot.Shops.Load(399);\n\
                   Core.SellItem(\"Junk\");\n\
                   Core.ToBank(\"Frogzard Tongue\");\n\
                   Bot.Send.Packet(\"%xt%zm%whisper%1%hi%x%\");\n\
                   var c = new HttpClient();\n";
        let r = analyze_cs(src, Path::new("Busy.cs"));
        let kinds: Vec<RiskKind> = r.flags.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            vec![RiskKind::Buy, RiskKind::BlockedShop, RiskKind::Sell, RiskKind::Bank, RiskKind::RawPacket, RiskKind::OutsideGame]
        );
        assert!(r.blocked_reason().is_some_and(|b| b.contains("399")));
        assert!(r.flags[1].reason.starts_with("Line 2: "), "{:?}", r.flags[1]);
    }

    #[test]
    fn a_backslash_before_a_non_ascii_character_does_not_panic() {
        for src in [
            "var p = @\"C:\\\u{e9}\";",
            "var q = '\"'; // \\\u{e9}t\u{e9}",
            "\"\\\u{1F600}\" + Core.KillMonster(\"a\", \"b\", \"c\", \"d\");",
            "/* \\\u{e9} */ \"\\",
            "\\",
        ] {
            let r = analyze_cs(src, Path::new("U.cs"));
            assert!(r.parse_error.is_none(), "{src}");
        }
        assert_eq!(code_part("\"C:\\\u{e9}\"; // x", &mut Vec::new()), "\"C:\\\u{e9}\"; ");
    }

    /// Arbitrary text, weighted toward the characters the scanner treats specially.
    #[test]
    fn arbitrary_text_never_panics() {
        const PIECES: &[&str] = &[
            "\\", "\"", "'", "/", "*", "//", "/*", "*/", "(", ")", ",", "399", " ", "\n", "\r", "\t",
            "\u{e9}", "\u{1F600}", "\u{0}", "\u{202E}", "\u{FEFF}", "\u{10FFFF}", "\u{7FF}", "a", "Shops.Load(",
            "BuyItem(", "Send.Packet(", "//cs_include ", "@\"", "$\"", "{", "}",
        ];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..4000 {
            let len = (next() % 60) as usize;
            let mut text = String::new();
            for _ in 0..len {
                let n = next();
                if n % 5 == 0 {
                    // Any scalar value at all.
                    if let Some(c) = char::from_u32((n >> 8) as u32 % 0x11_0000) {
                        text.push(c);
                    }
                } else {
                    text.push_str(PIECES[(n >> 8) as usize % PIECES.len()]);
                }
            }
            let _ = analyze_cs(&text, Path::new("F.cs"));
        }
    }

    /// Every Skua script in the owner's library (read only; skipped when there is none).
    #[test]
    fn every_library_script_is_scanned_without_panicking() {
        let Some(home) = dirs::home_dir() else {
            return;
        };
        let root = home.join("Documents/BeastQuest/Scripts/skua-cs");
        if !root.is_dir() {
            println!("library scan skipped: no {}", root.display());
            return;
        }
        let mut stack = vec![root];
        let mut scanned = 0usize;
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.filter_map(Result::ok) {
                let p = e.path();
                let Ok(ft) = e.file_type() else { continue };
                if ft.is_dir() {
                    stack.push(p);
                } else if ft.is_file()
                    && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cs"))
                    && let Ok(bytes) = std::fs::read(&p)
                {
                    {
                        let _ = analyze_cs(&String::from_utf8_lossy(&bytes), &p);
                        scanned += 1;
                    }
                }
            }
        }
        println!("scanned {scanned} library scripts");
    }

    #[test]
    fn helper_risk_counts_every_kind_without_the_preview_cap() {
        let extra = helper_risk("Bot.Bank.Swap(1,2); Bot.Bank.EnsureSwap (3,4); Bot.Shops.Load\n(5); Bot.Shops.BuyItem (1); Core.BuyItem(2);");
        assert_eq!((extra.bank, extra.shop, extra.buy), (2, 1, 2));
        let mut src = String::new();
        for _ in 0..5 {
            src.push_str("Core.BuyItem(\"x\", 1, \"y\");\n");
        }
        src.push_str("Bot.Shops.Load(12);\nCore.SellItem(\"Junk\");\nCore.ToBank(\"A\");\nBot.Send.Packet(\"%xt%x%\");\n");
        src.push_str("File.ReadAllText(\"a\"); var c = new HttpClient();\n// Core.BuyItem(\"commented\", 1, \"out\");\n");
        let counts = helper_risk(&src);
        assert_eq!(
            counts,
            RiskCounts { shop: 1, buy: 5, sell: 1, bank: 1, raw_packet: 1, outside_game: 1, files: 1 }
        );
        // The preview's own list stays capped and limited to reach outside the game and files.
        assert!(include_flags(&src, "Helper.cs").iter().all(|f| matches!(f.kind, RiskKind::OutsideGame | RiskKind::Files)));
    }

    #[test]
    fn literals_cannot_hide_calls_from_any_scanner() {
        for prefix in [
            r##"var a = @"\" + "//";"##,
            "var a = @\"\\\" + \"/*\";\n",
            r##"char q = '"'; var u = "//";"##,
            r##"char q = '\''; char slash = '\\'; var u = "/*";"##,
            r##"var a = $@"a""\" + "/*";"##,
            r##"var a = @$"a""\" + "//";"##,
            "var a = @\"a\n/*\";\n",
            "var a = \"\"\"\n/*\n\"\"\";\n",
            r####"var a = """" "/*" """";"####,
            r####"var a = $"{F("//", @"\") }";"####,
            r####"var a = $$"""{{F("/*")}}""";"####,
            r####"var a = $"{date:yyyy//MM}";"####,
            r####"var a = $@"{date:yyyy/*MM}";"####,
            r####"var a = $"{F(name: "}//")}";"####,
            "var a = \"unfinished\n",
            "// comment\u{2028}",
            "var a = @\"a\n//cs_include end\"; var b = \"/*\";",
            "#region /* don't\n",
            "\u{feff}  # region \"/*\n",
            "/* a\n#region */\n",
        ] {
            let src = format!(r#"{prefix} Core.BuyItem("x", 1, "y"); File.Open("x"); // Core.SellItem(2)"#);
            let report = analyze_cs(&src, Path::new("A.cs"));
            assert!(report.flags.iter().any(|f| f.kind == RiskKind::Buy), "{src}");
            let counts = helper_risk(&src);
            assert_eq!((counts.buy, counts.sell), (1, 0), "{src}");
            assert_eq!(include_flags(&src, "A.cs").len(), 1, "{src}");
        }
    }

    #[test]
    fn text_skipped_by_a_directive_cannot_hide_calls() {
        for skipped in ["/*", "@\"", "var a = \"\"\"", "it's"] {
            let src = format!("#if NEVER\n{skipped}\n#endif\nvar u = \"//\"; Core.BuyItem(1); File.Open(\"x\");");
            let report = analyze_cs(&src, Path::new("A.cs"));
            assert!(report.flags.iter().any(|f| f.kind == RiskKind::Buy), "{src}");
            assert_eq!(helper_risk(&src).buy, 1, "{src}");
            assert_eq!(include_flags(&src, "A.cs").len(), 1, "{src}");
        }
    }

    #[test]
    fn nested_interpolation_keeps_the_expression_and_following_code() {
        let src = r####"var a = $@"{F("//", $"{G("//")}", Core.BuyItem(1))}";
var b = $$"""
    {{F("/*", Core.BuyItem(2))}}
    """;
Core.BuyItem(3);"####;
        assert_eq!(helper_risk(src).buy, 3);
        assert_eq!(analyze_cs(src, Path::new("A.cs")).flags.len(), 3);
    }

    #[test]
    fn comments_and_strings_are_told_apart() {
        let mut stack = Vec::new();
        assert_eq!(code_part("a(\"x // y\"); // z", &mut stack), "a(\"x // y\"); ");
        assert_eq!(code_part("b /* c", &mut stack), "b ");
        assert!(matches!(stack.last(), Some(Frame::Block)));
        assert_eq!(code_part("d */ e", &mut stack), " e");
        assert!(stack.is_empty());
        assert_eq!(int_args("Shops.Load( 12 , x)", "Shops.Load("), vec![12]);
    }
}
